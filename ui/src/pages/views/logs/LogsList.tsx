import { useMemo, useRef, useState } from "react";
import { ListTree, Search, SearchX } from "lucide-react";
import type { EventFacets, EventsEnvelope, EventView } from "../../../api/events";
import { cn } from "@/lib/utils";
import { LogLevelBadge } from "./LogLevelBadge";
import { LogFilterMenu, type FilterAxis } from "./LogFilterMenu";
import {
  displayIdTail,
  eventAriaLabel,
  eventKeyMask,
  formatTimeLocal,
  keyOptions,
  levelOptions,
  noMatchDescription,
  sourceCell,
  sourceOptions,
  splitMessage,
  topBarCount,
  type ActiveFilters,
  type FilterOption,
  type SourceTarget,
} from "./display";

/**
 * Logs screen surface (`design-project/docs/design/specs/logs.md`,
 * `contracts.md` §23): 64px top bar (title, count, 240×36 search, `Live`),
 * 52px panel header (`All events`, count badge, three filter inputs),
 * 5-column desktop table (88/76/150/flex/150, 48px rows), 390px two-line
 * rows, empty and no-match states, live tail pause with a `N new` chip.
 *
 * The page owns the data; this file owns the client-side search text and
 * the open-filter popover. Row cell shadows the mask via `keyMask` — the
 * plaintext token never reaches this component.
 */

const EMPTY_FACETS: EventFacets = {
  level: { debug: 0, info: 0, warn: 0, error: 0 },
  source: [],
  virtual_key: [],
};

function messageMatches(event: EventView, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (needle.length === 0) return true;
  return event.message.toLowerCase().includes(needle);
}

/** Single-line message; the cause after the first `: ` takes the level colour. */
function LogMessage({ event }: { event: EventView }) {
  const { lead, cause } = splitMessage(event.message);
  const tone =
    event.level === "error"
      ? "text-destructive"
      : event.level === "warn"
        ? "text-warning"
        : event.level === "info"
          ? "text-muted"
          : "text-faint";
  return (
    <span
      data-testid="log-row-message"
      title={event.message}
      className={cn(
        "block truncate text-xs/[16px]",
        event.level === "debug" ? "text-muted" : "text-label",
      )}
    >
      {lead}
      {cause !== null ? <span className={cn("font-medium", tone)}>{cause}</span> : null}
    </span>
  );
}

function LiveToggle({
  live,
  onChange,
  className,
  testId = "logs-live",
}: {
  live: boolean;
  onChange: (live: boolean) => void;
  className?: string;
  testId?: string;
}) {
  return (
    <button
      type="button"
      data-testid={testId}
      aria-pressed={live}
      onClick={() => onChange(!live)}
      className={cn(
        "inline-flex shrink-0 items-center gap-1.5 rounded-[7px] text-xs/[16px] font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
        live ? "console-glass text-white" : "console-quiet text-muted",
        className,
      )}
    >
      <span
        aria-hidden="true"
        className={cn("size-1.5 shrink-0 rounded-full", live ? "bg-success" : "bg-faint")}
      />
      {live ? "Live" : "Paused"}
    </button>
  );
}

function DesktopRow({
  event,
  serverMap,
  vmcpMap,
}: {
  event: EventView;
  serverMap: Map<string, SourceTarget>;
  vmcpMap: Map<string, SourceTarget>;
}) {
  const source = sourceCell(event, serverMap, vmcpMap);
  const mask = eventKeyMask(event.virtual_key_display_id);
  const tail = displayIdTail(event.virtual_key_display_id);
  return (
    <tr
      data-testid="log-row"
      tabIndex={0}
      aria-label={eventAriaLabel(event, source.name)}
      className="h-12 border-b border-hairline transition-colors last:border-b-0 hover:bg-glass focus-visible:bg-glass focus-visible:outline-none"
    >
      <td className="py-0 pl-4 pr-3">
        <span
          data-testid="log-row-time"
          className="block whitespace-nowrap font-mono text-[11px]/[16px] text-faint"
        >
          {formatTimeLocal(event.at)}
        </span>
      </td>
      <td className="py-0 pr-3">
        <LogLevelBadge level={event.level} />
      </td>
      <td className="py-0 pr-3" data-testid="log-row-server">
        <div className="flex min-w-0 flex-col">
          <span className="truncate text-xs/[16px] text-label" title={source.name}>
            {source.name}
          </span>
          {source.slug !== null ? (
            <span className="hidden truncate font-mono text-[10px]/[14px] text-faint lg:block">
              {source.slug}
            </span>
          ) : null}
        </div>
      </td>
      <td className="min-w-0 py-0 pr-4">
        <LogMessage event={event} />
      </td>
      <td className="min-w-0 py-0 pr-4" data-testid="log-row-key">
        {event.virtual_key_display_id === null ? (
          <span className="font-mono text-[11px]/[16px] text-faint">—</span>
        ) : (
          <>
            <span
              className="hidden truncate font-mono text-[11px]/[16px] text-muted lg:block"
              title={mask}
            >
              {mask}
            </span>
            <span className="truncate font-mono text-[11px]/[16px] text-muted lg:hidden">
              {tail !== null ? `…${tail}` : mask}
            </span>
          </>
        )}
      </td>
    </tr>
  );
}

/** 390px two-line row: line one time/level/source/mask, line two message. */
function MobileRow({
  event,
  serverMap,
  vmcpMap,
}: {
  event: EventView;
  serverMap: Map<string, SourceTarget>;
  vmcpMap: Map<string, SourceTarget>;
}) {
  const source = sourceCell(event, serverMap, vmcpMap);
  const mask = eventKeyMask(event.virtual_key_display_id);
  return (
    <div
      data-testid="log-row"
      tabIndex={0}
      role="group"
      aria-label={eventAriaLabel(event, source.name)}
      className="flex h-[65px] flex-col justify-center gap-1 border-b border-hairline px-4 py-0 transition-colors last:border-b-0 hover:bg-glass focus-visible:bg-glass focus-visible:outline-none"
    >
      <div className="flex min-w-0 items-center gap-2">
        <span
          data-testid="log-row-time"
          className="shrink-0 font-mono text-[11px]/[16px] text-faint"
        >
          {formatTimeLocal(event.at)}
        </span>
        <LogLevelBadge level={event.level} />
        <span
          data-testid="log-row-server"
          className="min-w-0 flex-1 truncate text-xs/[16px] text-muted"
          title={source.name}
        >
          {source.name}
        </span>
        <span
          data-testid="log-row-key"
          className="shrink-0 font-mono text-[11px]/[16px] text-muted"
          title={mask}
        >
          {mask}
        </span>
      </div>
      <LogMessage event={event} />
    </div>
  );
}

export interface LogsListProps {
  envelope: EventsEnvelope | undefined;
  servers: SourceTarget[];
  vmcps: SourceTarget[];
  keyStatus: Map<string, string> | undefined;
  filters: ActiveFilters;
  onFilterChange: (axis: FilterAxis, value: string) => void;
  onClearFilters: () => void;
  live: boolean;
  onLiveChange: (live: boolean) => void;
  pendingCount: number;
  isPending: boolean;
  isError: boolean;
  errorMessage: string | null;
}

export function LogsList({
  envelope,
  servers,
  vmcps,
  keyStatus,
  filters,
  onFilterChange,
  onClearFilters,
  live,
  onLiveChange,
  pendingCount,
  isPending,
  isError,
  errorMessage,
}: LogsListProps) {
  const [query, setQuery] = useState("");
  const [openAxis, setOpenAxis] = useState<FilterAxis | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);

  const serverMap = useMemo(
    () => new Map(servers.map((target) => [target.id, target])),
    [servers],
  );
  const vmcpMap = useMemo(
    () => new Map(vmcps.map((target) => [target.id, target])),
    [vmcps],
  );

  const facets = envelope?.facets ?? EMPTY_FACETS;
  const items = envelope?.items ?? [];
  const total = envelope?.total ?? 0;
  const filteredTotal = envelope?.filtered_total ?? 0;

  const shown = useMemo(() => items.filter((event) => messageMatches(event, query)), [items, query]);
  const searching = query.trim().length > 0;
  const countText = topBarCount(shown.length, filteredTotal, total, searching);

  const optionsByAxis: Record<FilterAxis, FilterOption[]> = {
    level: levelOptions(facets),
    source: sourceOptions(facets, serverMap, vmcpMap),
    key: keyOptions(facets),
  };
  const valueByAxis: Record<FilterAxis, string> = {
    level: filters.level,
    source: filters.source,
    key: filters.virtualKeyId,
  };
  const dimmedKeys = useMemo(() => {
    if (keyStatus === undefined) return undefined;
    const dimmed = new Set<string>();
    for (const option of keyOptions(facets)) {
      if (option.value === "") continue;
      if (keyStatus.get(option.value) !== "active") dimmed.add(option.value);
    }
    return dimmed;
  }, [facets, keyStatus]);

  function clearEverything() {
    setQuery("");
    onClearFilters();
  }

  function searchInstead() {
    clearEverything();
    searchRef.current?.focus();
  }

  const selectedKeyLabel = (() => {
    if (filters.virtualKeyId === "") return null;
    return optionsByAxis.key.find((option) => option.value === filters.virtualKeyId)?.label ?? null;
  })();

  const noMatchText = noMatchDescription(
    filters,
    query,
    serverMap,
    vmcpMap,
    total,
    selectedKeyLabel,
  );

  const liveRegionText =
    !live && pendingCount > 0
      ? `${pendingCount} new ${pendingCount === 1 ? "event" : "events"}`
      : "";

  return (
    <div className="flex h-[calc(100vh-4rem)] flex-col" data-testid="logs-page">
      <header
        className="flex h-[54px] shrink-0 items-center justify-between gap-3 border-b border-line px-4 sm:h-16 sm:px-8"
        data-testid="logs-top-bar"
      >
        <div className="flex min-w-0 items-baseline gap-2.5">
          <h1 className="text-lg/[24px] font-semibold tracking-[-0.2px] text-ink sm:text-xl/[28px] sm:tracking-[-0.3px]">
            Logs
          </h1>
          <span
            className="text-[13px]/[18px] text-faint"
            data-testid="logs-count"
            aria-live="off"
          >
            {countText}
          </span>
        </div>
        <div className="flex items-center gap-2 sm:gap-3">
          <div className="relative hidden sm:block">
            <Search
              className="pointer-events-none absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-faint"
              aria-hidden="true"
            />
            <input
              ref={searchRef}
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              data-testid="logs-search"
              aria-label="Search messages"
              placeholder="Search messages…"
              className="h-9 w-[240px] rounded-lg border border-line bg-glass pl-9 pr-3 text-[13px]/[18px] text-ink placeholder:text-faint focus-visible:border-white/24 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            />
          </div>
          <LiveToggle live={live} onChange={onLiveChange} className="hidden h-9 px-2.5 sm:inline-flex" />
        </div>
      </header>

      <div className="flex min-h-0 flex-1 flex-col gap-3 px-3.5 py-3.5 sm:p-8">
        <section
          className="relative flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border border-line bg-panel"
          aria-label="Logs"
          aria-busy={isPending}
          data-testid="logs-panel"
        >
          <div
            className="flex shrink-0 flex-col gap-2.5 border-b border-hairline px-3 py-2.5 sm:h-[52px] sm:flex-row sm:items-center sm:justify-between sm:gap-4 sm:px-5 sm:py-0"
            data-testid="logs-panel-header"
          >
            <div className="flex items-center justify-between gap-2 sm:justify-start">
              <div className="flex items-center gap-2">
                <h2 className="text-sm/[20px] font-semibold text-ink">All events</h2>
                <span
                  className="inline-flex h-5 items-center rounded-md bg-glass-strong px-[7px] text-[11px]/[16px] font-medium text-muted"
                  data-testid="logs-count-badge"
                >
                  {shown.length}
                </span>
              </div>
              <LiveToggle
                live={live}
                onChange={onLiveChange}
                testId="logs-live-mobile"
                className="h-11 px-2.5 sm:hidden"
              />
            </div>
            <div className="flex items-center gap-2" data-testid="logs-filters">
              {(["level", "source", "key"] as const).map((axis) => (
                <LogFilterMenu
                  key={axis}
                  axis={axis}
                  options={optionsByAxis[axis]}
                  value={valueByAxis[axis]}
                  open={openAxis === axis}
                  onOpenChange={(open) => setOpenAxis(open ? axis : null)}
                  onApply={(value) => onFilterChange(axis, value)}
                  onReset={() => onFilterChange(axis, "")}
                  dimmedValues={axis === "key" ? dimmedKeys : undefined}
                />
              ))}
            </div>
          </div>

          <div
            className="sr-only"
            role="status"
            aria-live="polite"
            data-testid="logs-live-region"
          >
            {liveRegionText}
          </div>

          {isPending ? (
            <div
              className="flex flex-1 items-center justify-center py-10"
              data-testid="logs-loading"
            >
              <p className="text-sm text-muted">Loading events…</p>
            </div>
          ) : isError ? (
            <div className="flex flex-1 items-center justify-center px-6" data-testid="logs-load-error">
              <p role="alert" className="text-sm text-destructive">
                Could not load events: {errorMessage ?? "unknown error"}
              </p>
            </div>
          ) : total === 0 ? (
            <div
              className="flex flex-1 flex-col items-center px-4 pb-11 pt-11 text-center sm:justify-center sm:py-10"
              data-testid="logs-empty"
            >
              <div className="flex size-16 shrink-0 items-center justify-center rounded-2xl border border-line bg-glass">
                <ListTree className="size-7 text-faint" strokeWidth={1.6} aria-hidden="true" />
              </div>
              <div className="h-5 shrink-0" aria-hidden="true" />
              <h2 className="text-base/[24px] font-semibold text-ink">No events yet</h2>
              <div className="h-2 shrink-0" aria-hidden="true" />
              <p className="max-w-[300px] text-[13px]/[20px] text-muted sm:max-w-[360px]">
                Time, level, server, message and virtual key appear here as events arrive.
              </p>
              <div className="h-6 shrink-0" aria-hidden="true" />
              <p className="text-[11px]/[16px] text-faint">
                Logs are kept for 30 days, then dropped.
              </p>
            </div>
          ) : shown.length === 0 ? (
            <div
              className="flex flex-1 flex-col items-center px-4 pb-11 pt-11 text-center sm:justify-center sm:py-10"
              data-testid="logs-no-match"
            >
              <div className="flex size-16 shrink-0 items-center justify-center rounded-2xl border border-line bg-glass">
                <SearchX className="size-7 text-faint" strokeWidth={1.6} aria-hidden="true" />
              </div>
              <div className="h-5 shrink-0" aria-hidden="true" />
              <h2 className="text-base/[24px] font-semibold text-ink">
                No events match these filters
              </h2>
              <div className="h-2 shrink-0" aria-hidden="true" />
              <p
                className="max-w-[300px] text-[13px]/[20px] text-muted sm:max-w-[360px]"
                data-testid="logs-no-match-description"
              >
                {noMatchText}
              </p>
              <div className="h-6 shrink-0" aria-hidden="true" />
              <div className="flex flex-wrap items-center justify-center gap-2">
                <button
                  type="button"
                  data-testid="logs-no-match-clear"
                  onClick={clearEverything}
                  className="console-glass inline-flex h-11 items-center rounded-[10px] px-4 text-[13px]/[18px] font-medium text-white sm:h-9 sm:rounded-lg sm:px-3.5"
                >
                  Clear filters
                </button>
                <button
                  type="button"
                  data-testid="logs-no-match-search"
                  onClick={searchInstead}
                  className="console-quiet inline-flex h-11 items-center rounded-[10px] px-4 text-[13px]/[18px] font-medium text-label sm:h-9 sm:rounded-lg sm:px-3.5"
                >
                  Search messages instead
                </button>
              </div>
            </div>
          ) : (
            <div className="relative min-h-0 flex-1 overflow-y-auto" data-testid="logs-scroll">
              {!live && pendingCount > 0 ? (
                <div className="pointer-events-none sticky top-2 z-20 flex justify-center">
                  <button
                    type="button"
                    data-testid="logs-new-chip"
                    onClick={() => onLiveChange(true)}
                    className="pointer-events-auto inline-flex h-7 items-center rounded-full border border-white/10 bg-elevated px-3 text-[11px]/[16px] font-medium text-ink shadow-[0_8px_24px_rgba(0,0,0,0.5)]"
                  >
                    {pendingCount} new
                  </button>
                </div>
              ) : null}

              <div className="hidden sm:block">
                <table
                  className="w-full table-fixed border-collapse"
                  data-testid="logs-table"
                  aria-label="Events"
                >
                  <colgroup>
                    <col style={{ width: "88px" }} />
                    <col style={{ width: "76px" }} />
                    <col style={{ width: "150px" }} />
                    <col />
                    <col style={{ width: "150px" }} />
                  </colgroup>
                  <thead data-testid="logs-table-head">
                    <tr className="h-10 border-b border-hairline">
                      {(["Time", "Level", "Server", "Message", "Virtual key"] as const).map(
                        (label, column) => (
                          <th
                            key={label}
                            scope="col"
                            className={cn(
                              "sticky top-0 z-10 bg-surface py-0 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint",
                              column === 0
                                ? "pl-4 pr-3"
                                : column === 1 || column === 2
                                  ? "pr-3"
                                  : "pr-4",
                            )}
                          >
                            {label}
                          </th>
                        ),
                      )}
                    </tr>
                  </thead>
                  <tbody>
                    {shown.map((event) => (
                      <DesktopRow
                        key={event.id}
                        event={event}
                        serverMap={serverMap}
                        vmcpMap={vmcpMap}
                      />
                    ))}
                  </tbody>
                </table>
              </div>
              <div className="sm:hidden" data-testid="logs-cards">
                {shown.map((event) => (
                  <MobileRow
                    key={event.id}
                    event={event}
                    serverMap={serverMap}
                    vmcpMap={vmcpMap}
                  />
                ))}
              </div>
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
