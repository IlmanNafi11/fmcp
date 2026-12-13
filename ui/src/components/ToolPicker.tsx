import { useMemo, useRef, useState } from "react";
import { X } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import type { VmcpRuleMode } from "@/api/virtual";

/** One pickable tool: name is the grant pattern; title/description aid scanning. */
export interface PickerTool {
  name: string;
  title?: string | null;
  description?: string | null;
}

/** A stored pattern that cannot be a checkbox (non-exact glob or absent from the snapshot). */
export interface PickerChip {
  pattern: string;
  mode: VmcpRuleMode;
}

export interface ToolPickerProps {
  tools: PickerTool[];
  /** Exact tool names currently checked for the ACTIVE mode list. */
  selected: ReadonlySet<string>;
  onToggle: (name: string) => void;
  /**
   * Batched toggle for Select-all/Clear-visible: called ONCE with every
   * visible name that needs flipping. Parents must apply these as one
   * state update — looping `onToggle` per tool rebuilds each next list
   * from the same render-time snapshot, so only the last toggle would
   * survive (stale-closure overwrite).
   */
  onToggleMany: (names: string[], checked: boolean) => void;
  chips: PickerChip[];
  onRemoveChip: (pattern: string, mode: VmcpRuleMode) => void;
  disabled?: boolean;
  testId: string;
  /** Shown when `tools` is empty (caller owns snapshot-missing wording). */
  emptyHint?: string;
  /**
   * Universe identity for the search-filter reset: when it changes the
   * query clears. Callers pass the target/server-scope key they already
   * have (`group.clientId` + scope) — never a per-render object — so a
   * correct key cannot be forgotten the way memoizing `tools` could.
   */
  resetKey?: string;
}

/**
 * Checkbox list for one server's tools (Task 7), shared by VmcpForm
 * and GrantsEditor. Search filters by name/title/description;
 * select-all/clear act on the visible rows only. Stored patterns
 * that are not exact names present in `tools` render as removable
 * chips above the list (D4) so legacy globs round-trip visibly
 * instead of vanishing. An empty `tools` list shows `emptyHint` —
 * never fabricated rows.
 */
export function ToolPicker({
  tools,
  selected,
  onToggle,
  onToggleMany,
  chips,
  onRemoveChip,
  disabled = false,
  testId,
  emptyHint,
  resetKey,
}: ToolPickerProps) {
  const [query, setQuery] = useState("");
  // Reset the filter when the tool universe changes (new server /
  // target): a stale query would hide the new server's tools behind
  // a no-match empty state. Keyed on `resetKey` (caller-supplied
  // universe identity), NOT on `tools` array identity: React Query
  // returns a fresh array on every refetch, so identity-based reset
  // would clear a filter the admin is actively typing against the
  // same server.
  const prevResetKeyRef = useRef(resetKey);
  if (prevResetKeyRef.current !== resetKey) {
    prevResetKeyRef.current = resetKey;
    if (query.length > 0) setQuery("");
  }
  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (q.length === 0) return tools;
    return tools.filter(
      (tool) =>
        tool.name.toLowerCase().includes(q) ||
        (tool.title ?? "").toLowerCase().includes(q) ||
        (tool.description ?? "").toLowerCase().includes(q),
    );
  }, [tools, query]);

  function toggleVisible(checked: boolean): void {
    const names = visible
      .filter((tool) => checked !== selected.has(tool.name))
      .map((tool) => tool.name);
    if (names.length > 0) onToggleMany(names, checked);
  }

  return (
    <div data-testid={`${testId}-picker`}>
      {chips.length > 0 ? (
        <div className="mb-2 flex flex-wrap gap-1.5" data-testid={`${testId}-chips`}>
          {chips.map((chip) => (
            <span
              key={`${chip.mode}:${chip.pattern}`}
              data-testid={`${testId}-chip-${chip.pattern}`}
              className="inline-flex items-center gap-1 rounded-full border border-line bg-black/5 px-2 py-0.5 font-mono text-xs"
            >
              <span className="text-muted">{chip.mode === "include" ? "+" : "−"}</span>
              {chip.pattern}
              <button
                type="button"
                disabled={disabled}
                aria-label={`Remove pattern ${chip.pattern}`}
                data-testid={`${testId}-chip-remove-${chip.pattern}`}
                onClick={() => onRemoveChip(chip.pattern, chip.mode)}
                className="rounded-full p-0.5 hover:bg-black/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:opacity-50"
              >
                <X className="h-3 w-3" />
              </button>
            </span>
          ))}
        </div>
      ) : null}

      {tools.length === 0 ? (
        <p className="text-sm text-muted" data-testid={`${testId}-empty`}>
          {emptyHint ?? "No tools available."}
        </p>
      ) : (
        <>
          <div className="mb-2 flex flex-wrap items-center gap-2">
            <Input
              type="search"
              value={query}
              disabled={disabled}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Filter tools…"
              aria-label="Filter tools"
              data-testid={`${testId}-search`}
              className="min-h-9 w-48"
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={disabled}
              data-testid={`${testId}-select-all`}
              onClick={() => toggleVisible(true)}
            >
              Select all visible
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={disabled}
              data-testid={`${testId}-clear`}
              onClick={() => toggleVisible(false)}
            >
              Clear visible
            </Button>
          </div>
          {visible.length === 0 ? (
            <p className="text-sm text-muted" data-testid={`${testId}-no-match`}>
              No tools match “{query.trim()}”.
            </p>
          ) : (
            <ul
              className="max-h-64 space-y-1 overflow-y-auto pr-1"
              data-testid={`${testId}-tools`}
            >
              {visible.map((tool) => (
                <li key={tool.name}>
                  <label
                    className={cn(
                      "flex min-h-10 cursor-pointer items-start gap-2 rounded-md px-2 py-1.5 hover:bg-black/5",
                      disabled && "cursor-not-allowed opacity-50",
                    )}
                  >
                    <Checkbox
                      checked={selected.has(tool.name)}
                      disabled={disabled}
                      data-testid={`${testId}-tool-${tool.name}`}
                      onCheckedChange={() => onToggle(tool.name)}
                    />
                    <span className="min-w-0">
                      <span className="block truncate font-mono text-sm">{tool.name}</span>
                      {tool.title ? (
                        <span className="block truncate text-xs font-medium">{tool.title}</span>
                      ) : null}
                      {tool.description ? (
                        <span className="block truncate text-xs text-muted">
                          {tool.description}
                        </span>
                      ) : null}
                    </span>
                  </label>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </div>
  );
}
