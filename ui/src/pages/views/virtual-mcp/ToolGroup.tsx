import { useMemo, useState } from "react";
import { Search } from "lucide-react";
import type { ServerToolDef } from "../../../api/servers";
import { Checkbox } from "@/components/ui/checkbox";
import { ServerIcon } from "../servers/ServerIcon";
import { cn } from "@/lib/utils";

/**
 * One attached account's tool group (`docs/design/specs/virtual-mcp.md` →
 * Tool rules, `components.md` → Tool row): head (18px mark, server + account
 * name, `<n> tools`), a 26px filter with a tri-state select-all checkbox and
 * a `<n> selected` count on the right, and 28px checkbox rows capped at 3
 * collapsed with `Show <n> more`; expanded shows the whole filtered list
 * in a scroll area, so `Show <n> more` never promises rows it hides
 * (spec → Tool rules → Collapsed list: the group owns the scroll, not a
 * second cap). The filter matches tool
 * names only; select-all acts on the WHOLE group, including rows hidden
 * by the filter (spec → Tool rules → Select-all checkbox).
 *
 * Selection is a list of tool names (not patterns): an empty list means
 * "every tool of this server" and is sent as an include `*` rule, while
 * every tool selected is also sent as `*` (the spec's "nothing checked
 * means every tool is exposed"). The group never writes anything itself.
 */

const COLLAPSED_ROWS = 3;

export function ToolGroup({
  serverId,
  serverName,
  serverSlug,
  accountId,
  accountName,
  tools,
  loading,
  error,
  selected,
  disabled,
  onChange,
}: {
  serverId: string;
  serverName: string;
  serverSlug: string;
  accountId?: string;
  accountName?: string;
  tools: ServerToolDef[];
  loading: boolean;
  error: boolean;
  /** Checked tool names; empty means "all tools" (submits include `*`). */
  selected: string[];
  disabled: boolean;
  onChange: (next: string[]) => void;
}) {
  const [query, setQuery] = useState("");
  const [expanded, setExpanded] = useState(false);
  const hasAccount = accountId !== undefined && accountId.length > 0;
  const groupId = hasAccount ? `${serverId}-${accountId}` : serverId;
  const displayName =
    accountName !== undefined && accountName.length > 0
      ? `${serverName} · ${accountName}`
      : serverName;

  const allNames = useMemo(() => tools.map((tool) => tool.name), [tools]);
  const selectedSet = useMemo(() => new Set(selected), [selected]);
  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (needle.length === 0) return tools;
    return tools.filter((tool) => tool.name.toLowerCase().includes(needle));
  }, [tools, query]);

  const allSelected = allNames.length > 0 && allNames.every((name) => selectedSet.has(name));
  const someSelected = selected.length > 0 && !allSelected;
  const effectiveCount = selected.length === 0 ? allNames.length : selected.length;

  function toggleAll(checked: boolean): void {
    // Select-all acts on the whole group, not just the filtered rows.
    onChange(checked ? [...allNames] : []);
  }

  function toggleTool(name: string, checked: boolean): void {
    const next = checked
      ? [...selected.filter((item) => item !== name), name]
      : selected.filter((item) => item !== name);
    onChange(next);
  }

  const shown = expanded ? visible : visible.slice(0, COLLAPSED_ROWS);
  const hidden = visible.length - shown.length;

  return (
    <div
      role="group"
      aria-label={`${displayName} tools`}
      data-testid={`vmcp-tool-group-${groupId}`}
      className="flex flex-col gap-1.5 rounded-[10px] border border-white/[0.08] bg-white/[0.02] p-2 pb-1.5"
    >
      <div className="flex items-center gap-2 px-1">
        <ServerIcon name={serverName} slug={serverSlug} size={18} />
        <span className="truncate text-xs/[16px] font-medium text-ink" title={displayName}>
          {serverName}
          {hasAccount && accountName !== undefined && accountName.length > 0 ? (
            <span className="font-normal text-muted"> · {accountName}</span>
          ) : null}
        </span>
        <span className="font-mono text-[11px]/[16px] text-faint" data-testid="vmcp-group-total">
          {tools.length} tools
        </span>
      </div>

      {error ? (
        <p className="px-1 text-[11px]/[16px] text-faint" data-testid="vmcp-group-error">
          Tools unavailable — the server did not answer.
        </p>
      ) : (
        <>
          <div className="flex h-[26px] items-center gap-2 rounded-md border border-line bg-glass px-2">
            <Checkbox
              aria-label={`Select all ${displayName} tools`}
              data-testid={`vmcp-group-select-all-${groupId}`}
              checked={allSelected ? true : someSelected ? "indeterminate" : false}
              disabled={disabled || loading || tools.length === 0}
              onCheckedChange={(checked) => toggleAll(checked === true)}
            />
            <Search className="size-3 shrink-0 text-faint" aria-hidden="true" />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              data-testid={`vmcp-group-filter-${groupId}`}
              aria-label={`Filter ${displayName} tools`}
              placeholder={`Filter ${displayName} tools…`}
              disabled={disabled || loading}
              className="h-full min-w-0 flex-1 bg-transparent font-mono text-[11px] text-ink outline-none placeholder:text-faint disabled:opacity-40"
            />
            <span
              className="shrink-0 font-mono text-[11px] text-faint"
              data-testid={`vmcp-group-selected-${groupId}`}
            >
              {effectiveCount} selected
            </span>
          </div>

          {loading ? (
            <p className="px-1 py-1 text-[11px]/[16px] text-faint">Loading tools…</p>
          ) : visible.length === 0 ? (
            <p className="px-1 py-1 text-[11px]/[16px] text-faint" data-testid="vmcp-group-empty">
              {query.trim().length > 0
                ? `No ${displayName} tools match`
                : "This server reports no tools in its snapshot."}
              {query.trim().length > 0 ? (
                <button
                  type="button"
                  className="ml-2 underline underline-offset-4 hover:text-ink"
                  onClick={() => setQuery("")}
                >
                  Clear filter
                </button>
              ) : null}
            </p>
          ) : (
            <ul
              className={cn(
                "flex flex-col",
                expanded && "max-h-[176px] overflow-y-auto overscroll-contain",
              )}
              role="group"
              aria-label={`${displayName} tool list`}
            >
              {shown.map((tool) => {
                const checked = selectedSet.has(tool.name);
                return (
                  <li key={tool.name}>
                    <label
                      className={cn(
                        "flex h-7 cursor-pointer items-center gap-2 rounded-[5px] px-1.5 transition-colors hover:bg-white/[0.03]",
                        disabled && "pointer-events-none opacity-40",
                      )}
                    >
                      <Checkbox
                        aria-label={tool.name}
                        checked={checked}
                        disabled={disabled}
                        onCheckedChange={(value) => toggleTool(tool.name, value === true)}
                      />
                      <span
                        className={cn(
                          "truncate font-mono text-[11px]/[15px]",
                          checked ? "text-ink" : "text-label",
                        )}
                      >
                        {tool.name}
                      </span>
                    </label>
                  </li>
                );
              })}
              {hidden > 0 && (
                <li>
                  <button
                    type="button"
                    data-testid={`vmcp-group-show-more-${groupId}`}
                    aria-expanded={expanded}
                    className="h-7 w-full rounded-[5px] px-1.5 text-left font-mono text-[11px] text-muted hover:bg-white/[0.03] hover:text-ink"
                    onClick={() => setExpanded((prev) => !prev)}
                  >
                    {expanded ? "Show less" : `Show ${hidden} more`}
                  </button>
                </li>
              )}
            </ul>
          )}
        </>
      )}
    </div>
  );
}
