import { useState } from "react";
import type { GrantMode, GrantRow, GrantTargetKind } from "../../api/virtual";
import type { VmcpServerOption } from "./VmcpForm";

/**
 * Per-key grants editor (plan 04 Task 3).
 *
 * One row per grant: target kind (server / virtual MCP), target select,
 * mode (All / Include pattern / Exclude pattern), and a pattern input
 * shown for include/exclude modes. Saving replaces the key's whole
 * grant set (`PUT /api/virtual-keys/:id/grants`).
 *
 * There is no GET grants endpoint, so the editor always starts from a
 * fresh in-session row set (seeded with one blank row); the page notes
 * that saving replaces the set. Dropping a row therefore removes that
 * grant on save — the intended replace semantics.
 */

const inputClass = "w-full rounded-md border border-line px-2 py-1.5 text-sm";
const labelClass = "block text-sm font-medium";
const hintClass = "mt-1 text-xs text-muted";

function blankGrant(): GrantRow {
  return { targetKind: "server", targetId: "", toolPattern: "", mode: "all" };
}


export function GrantsEditor({
  servers,
  vmcps,
  pending,
  onSave,
}: {
  servers: VmcpServerOption[];
  vmcps: VmcpServerOption[];
  pending: boolean;
  onSave: (rows: GrantRow[]) => void;
}) {
  const [rows, setRows] = useState<GrantRow[]>([blankGrant()]);

  const setRow = (index: number, patch: Partial<GrantRow>) =>
    setRows((prev) => prev.map((row, i) => (i === index ? { ...row, ...patch } : row)));

  const addRow = () => setRows((prev) => [...prev, blankGrant()]);
  const removeRow = (index: number) =>
    setRows((prev) => prev.filter((_, i) => i !== index));

  return (
    <form
      className="space-y-3"
      onSubmit={(e) => {
        e.preventDefault();
        onSave(rows.filter((row) => row.targetId.trim().length > 0));
      }}
    >
      <p className={hintClass} data-testid="grants-editor-hint">
        Grants only narrow visibility. Saving replaces this key&apos;s whole grant set — rows
        without a target are dropped, and a key with no grants sees no tools.
      </p>

      <div className="space-y-2">
        {rows.map((row, index) => {
          const options = row.targetKind === "server" ? servers : vmcps;
          return (
            <div key={index} className="flex flex-wrap items-end gap-2" data-testid="grant-row">
              <label className={labelClass}>
                Target
                <select
                  data-testid="grant-target-kind"
                  className={`${inputClass} mt-1`}
                  value={row.targetKind}
                  onChange={(e) =>
                    setRow(index, {
                      targetKind: e.target.value as GrantTargetKind,
                      targetId: "",
                    })
                  }
                >
                  <option value="server">Server</option>
                  <option value="vmcp">Virtual MCP</option>
                </select>
              </label>
              <label className={`${labelClass} min-w-44 flex-1`}>
                {row.targetKind === "server" ? "Server" : "Virtual MCP"}
                <select
                  data-testid="grant-target"
                  className={`${inputClass} mt-1`}
                  value={row.targetId}
                  onChange={(e) => setRow(index, { targetId: e.target.value })}
                >
                  <option value="">
                    {options.length === 0
                      ? `No ${row.targetKind === "server" ? "servers" : "virtual MCPs"} yet`
                      : "Select target…"}
                  </option>
                  {options.map((option) => (
                    <option key={option.id} value={option.id}>
                      {option.name} ({option.slug})
                    </option>
                  ))}
                </select>
              </label>
              <label className={labelClass}>
                Mode
                <select
                  data-testid="grant-mode"
                  className={`${inputClass} mt-1`}
                  value={row.mode}
                  onChange={(e) => setRow(index, { mode: e.target.value as GrantMode })}
                >
                  <option value="all">All tools</option>
                  <option value="include">Include pattern</option>
                  <option value="exclude">Exclude pattern</option>
                </select>
              </label>
              {row.mode !== "all" && (
                <label className={`${labelClass} min-w-36 flex-1`}>
                  Tool pattern
                  <input
                    data-testid="grant-pattern"
                    className={`${inputClass} mt-1 font-mono`}
                    placeholder="get_*"
                    value={row.toolPattern}
                    onChange={(e) => setRow(index, { toolPattern: e.target.value })}
                  />
                </label>
              )}
              <button
                type="button"
                data-testid="grant-remove"
                className="rounded-md border border-line px-2 py-1.5 text-sm text-red-700 hover:bg-red-50"
                onClick={() => removeRow(index)}
              >
                Remove
              </button>
            </div>
          );
        })}
      </div>

      <div className="flex gap-2">
        <button
          type="button"
          data-testid="grant-add"
          onClick={addRow}
        >
          Add grant
        </button>
        <button
          data-testid="grants-save"
          disabled={pending}
          className="rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-white disabled:opacity-50"
        >
          {pending ? "Saving…" : "Save grants"}
        </button>
      </div>

    </form>
  );
}
