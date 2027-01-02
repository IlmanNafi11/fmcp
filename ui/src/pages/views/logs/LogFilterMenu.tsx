import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { ChevronDown, X } from "lucide-react";
import type { EventLevel } from "../../../api/events";
import { cn } from "@/lib/utils";
import type { FilterOption } from "./display";

/**
 * Log Filter Menu (`design-project/docs/design/specs/logs.md`,
 * `components.md` → Log Filter Menu): one 224px component rendered as
 * four instances (Level, Server, Account, Virtual key) — the filter input
 * trigger plus its dropdown panel. The panel has a header (axis + total), option
 * rows (30px, dot on Level, label, count, tick), a rule and a footer
 * (`Reset` clears the axis and closes, `Apply` commits the drafted option
 * and closes). Options and counts come from the §23 envelope facets.
 *
 * Clicking an option moves the tick to it without changing the applied
 * filter; only `Apply` commits. Escape closes and returns focus to the
 * input. Focus is trapped inside the open panel.
 */

export type FilterAxis = "level" | "source" | "account" | "key";

export const AXIS_LABEL: Record<FilterAxis, string> = {
  level: "level",
  source: "server",
  account: "account",
  key: "virtual key",
};

export const AXIS_HEADING: Record<FilterAxis, string> = {
  level: "Level",
  source: "Server",
  account: "Account",
  key: "Virtual key",
};

/**
 * Dropdown anchoring per axis: the bar sits on the panel header's right
 * edge, so the Server menu would clip past the panel when left-aligned at
 * desktop width and the Virtual key menu at both widths. Keep every
 * 224px panel inside the header: Level opens right (left edge at its
 * trigger), Server aligns right from `sm` up, Virtual key always aligns
 * right to its trigger's end.
 */
const PANEL_POS: Record<FilterAxis, string> = {
  level: "left-0",
  source: "left-0 sm:left-auto sm:right-0",
  account: "right-0",
  key: "right-0",
};

const LEVEL_DOT: Record<EventLevel, string> = {
  error: "bg-destructive",
  warn: "bg-warning",
  info: "bg-muted",
  debug: "bg-faint",
};

function optionAriaName(option: FilterOption, selected: boolean): string {
  const word = option.count === 1 ? "event" : "events";
  const base = `${option.label}, ${option.count} ${word}`;
  return selected ? `${base}, selected` : base;
}

export function LogFilterMenu({
  axis,
  options,
  value,
  open,
  onOpenChange,
  onApply,
  onReset,
  dimmedValues,
}: {
  axis: FilterAxis;
  options: FilterOption[];
  /** Applied axis value ("" = All). */
  value: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onApply: (value: string) => void;
  onReset: () => void;
  dimmedValues?: Set<string>;
}) {
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const [draft, setDraft] = useState(value);

  const selected = options.find((option) => option.value === value) ?? null;
  const total = options[0]?.count ?? 0;
  const isSet = value !== "";
  const accessibleName = isSet
    ? `Filter by ${AXIS_LABEL[axis]}: ${selected?.label ?? value}`
    : `Filter by ${AXIS_LABEL[axis]}`;

  // Reset the draft to the applied value whenever the panel opens.
  useEffect(() => {
    if (open) setDraft(value);
  }, [open, value]);

  useEffect(() => {
    if (!open) return;
    const initial =
      panelRef.current?.querySelector<HTMLElement>('[role="option"][aria-selected="true"]') ??
      panelRef.current?.querySelector<HTMLElement>('[role="option"]');
    initial?.focus();
  }, [open]);

  function closeAndReturnFocus() {
    onOpenChange(false);
    triggerRef.current?.focus();
  }

  function applyDraft() {
    onApply(draft);
    closeAndReturnFocus();
  }

  function resetAxis() {
    onReset();
    closeAndReturnFocus();
  }

  function onTriggerKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (event.key === "ArrowDown" || event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      onOpenChange(true);
    } else if (event.key === "Escape" && open) {
      event.preventDefault();
      closeAndReturnFocus();
    }
  }

  function focusables(): HTMLElement[] {
    if (panelRef.current === null) return [];
    return Array.from(
      panelRef.current.querySelectorAll<HTMLElement>(
        '[role="option"], [data-testid$="-reset"], [data-testid$="-apply"]',
      ),
    );
  }

  function onPanelKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape") {
      event.preventDefault();
      closeAndReturnFocus();
      return;
    }
    if (event.key === "Tab") {
      // Focus trap: cycle within the panel without leaving to the page.
      const items = focusables();
      if (items.length === 0) return;
      event.preventDefault();
      const index = items.indexOf(document.activeElement as HTMLElement);
      const step = event.shiftKey ? -1 : 1;
      const next = (index + step + items.length) % items.length;
      items[next]?.focus();
      return;
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const items = Array.from(
      panelRef.current?.querySelectorAll<HTMLElement>('[role="option"]') ?? [],
    );
    if (items.length === 0) return;
    const index = items.indexOf(document.activeElement as HTMLElement);
    const next =
      event.key === "ArrowDown"
        ? (index + 1) % items.length
        : (index - 1 + items.length) % items.length;
    items[next]?.focus();
  }

  return (
    <div
      className="relative flex min-w-0 flex-1 sm:flex-none"
      data-testid={`logs-filter-${axis}`}
    >
      <button
        ref={triggerRef}
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? `logs-filter-panel-${axis}` : undefined}
        aria-label={accessibleName}
        data-testid={`logs-filter-${axis}-trigger`}
        data-state={open ? "open" : isSet ? "set" : "rest"}
        onClick={() => onOpenChange(!open)}
        onKeyDown={onTriggerKeyDown}
        className={cn(
          "flex h-11 min-w-0 flex-1 items-center gap-1.5 rounded-[7px] border px-2.5 text-left text-xs/[16px] transition-colors focus-visible:outline-none sm:h-8 sm:flex-none sm:rounded-lg sm:px-2.5",
          open
            ? "border-white/20 bg-glass-strong ring-[3px] ring-white/[0.08]"
            : isSet
              ? "border-white/14 bg-glass-strong"
              : "border-line bg-glass",
        )}
      >
        {isSet && axis === "level" && selected?.level ? (
          <span
            aria-hidden="true"
            className={cn("size-1.5 shrink-0 rounded-full", LEVEL_DOT[selected.level])}
          />
        ) : null}
        <span
          className={cn(
            "min-w-0 flex-1 truncate",
            isSet
              ? cn("text-ink", axis === "key" && "font-mono text-[11px]/[16px]")
              : "text-faint",
          )}
        >
          {isSet ? (selected?.label ?? value) : AXIS_HEADING[axis]}
        </span>
        {isSet ? (
          <span
            role="button"
            tabIndex={0}
            aria-label={`Clear ${AXIS_LABEL[axis]} filter`}
            data-testid={`logs-filter-${axis}-clear`}
            className="flex size-4 shrink-0 items-center justify-center rounded text-faint hover:text-ink"
            onClick={(event) => {
              event.stopPropagation();
              onReset();
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                event.stopPropagation();
                onReset();
              }
            }}
          >
            <X className="size-3" aria-hidden="true" />
          </span>
        ) : (
          <ChevronDown className="size-3 shrink-0 text-faint" aria-hidden="true" />
        )}
      </button>

      {open ? (
        <div
          ref={panelRef}
          id={`logs-filter-panel-${axis}`}
          data-testid={`logs-filter-${axis}-panel`}
          onKeyDown={onPanelKeyDown}
          className={`absolute ${PANEL_POS[axis]} top-[calc(100%+8px)] z-30 w-[224px] rounded-[10px] border border-white/10 bg-elevated p-1 shadow-[0_12px_32px_rgba(0,0,0,0.6)]`}
        >
          <div
            className="flex h-7 items-center justify-between gap-2 px-2"
            data-testid={`logs-filter-${axis}-header`}
          >
            <span className="text-xs/[16px] font-semibold text-ink">{AXIS_HEADING[axis]}</span>
            <span
              className="text-[11px]/[16px] text-faint"
              data-testid={`logs-filter-${axis}-total`}
            >
              {total} {total === 1 ? "event" : "events"}
            </span>
          </div>

          <div
            role="listbox"
            aria-label={AXIS_HEADING[axis]}
            data-testid={`logs-filter-${axis}-listbox`}
            className="flex flex-col gap-px"
          >
            {options.map((option) => {
              const isTicked = option.value === draft;
              const dimmed =
                dimmedValues !== undefined &&
                option.value !== "" &&
                dimmedValues.has(option.value);
              return (
                <button
                  key={option.value || "__all__"}
                  type="button"
                  role="option"
                  aria-selected={isTicked}
                  aria-label={optionAriaName(option, isTicked)}
                  data-testid={`logs-filter-option-${axis}-${option.value || "all"}`}
                  onClick={() => setDraft(option.value)}
                  onDoubleClick={applyDraft}
                  className={cn(
                    "flex h-[30px] w-full items-center gap-2 rounded-md px-2 text-left text-xs/[16px] transition-colors hover:bg-glass-strong focus-visible:bg-glass-strong focus-visible:outline-none",
                    isTicked ? "bg-white/[0.05] text-ink" : "text-label",
                    dimmed && "opacity-50",
                  )}
                >
                  {axis === "level" && option.level ? (
                    <span
                      aria-hidden="true"
                      className={cn("size-1.5 shrink-0 rounded-full", LEVEL_DOT[option.level])}
                    />
                  ) : null}
                  <span
                    className={cn(
                      "min-w-0 flex-1 truncate",
                      axis === "key" && option.value !== "" && "font-mono text-[11px]/[16px]",
                    )}
                  >
                    {option.label}
                  </span>
                  <span className="shrink-0 text-[11px]/[16px] text-faint">{option.count}</span>
                  <span className="w-3 shrink-0 text-center text-[11px]" aria-hidden="true">
                    {isTicked ? "✓" : ""}
                  </span>
                </button>
              );
            })}
          </div>

          <div className="mx-4 my-1 h-px bg-white/[0.07]" aria-hidden="true" />

          <div className="flex h-9 items-center justify-between gap-2 px-1">
            <button
              type="button"
              data-testid={`logs-filter-${axis}-reset`}
              onClick={resetAxis}
              className="inline-flex h-7 items-center rounded-md border border-white/[0.08] bg-white/[0.03] px-2.5 text-[11px]/[16px] font-medium text-label transition-colors hover:bg-glass-strong focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            >
              Reset
            </button>
            <button
              type="button"
              data-testid={`logs-filter-${axis}-apply`}
              onClick={applyDraft}
              className="inline-flex h-7 items-center rounded-md bg-ink px-2.5 text-[11px]/[16px] font-semibold text-black transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            >
              Apply
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
