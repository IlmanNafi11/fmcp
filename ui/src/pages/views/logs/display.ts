import type { EventFacets, EventLevel, EventView } from "../../../api/events";
import { keyMask } from "../../../api/virtual";

const LEVEL_LABELS: Record<EventLevel, string> = {
  error: "Error",
  warn: "Warn",
  info: "Info",
  debug: "Debug",
};

/** Filter option order for the Level menu (`specs/logs.md` → Filter model). */
export const LEVEL_OPTION_ORDER: EventLevel[] = ["error", "warn", "info", "debug"];

export interface SourceTarget {
  id: string;
  slug: string;
  name: string;
}

export interface SourceCell {
  name: string;
  slug: string | null;
}

export interface FilterOption {
  value: string;
  label: string;
  count: number;
  level?: EventLevel;
}

/** `HH:MM:SS` local to the viewer; the list is one UTC day so never a date. */
export function formatTimeLocal(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "--:--:--";
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/**
 * Split a message at its first cause colon: the lead stays the row colour
 * and the cause after `: ` is highlighted in the level colour.
 */
export function splitMessage(message: string): { lead: string; cause: string | null } {
  const index = message.indexOf(": ");
  if (index === -1 || index + 2 >= message.length) {
    return { lead: message, cause: null };
  }
  return { lead: message.slice(0, index + 2), cause: message.slice(index + 2) };
}

/** Masked key label (`fmk_` + 12 bullets + display label tail), or `—`. */
export function eventKeyMask(displayId: string | null): string {
  if (displayId === null || displayId.length === 0) return "—";
  return keyMask(displayId);
}

/** Last four characters of the frozen display label for the row's accessible name. */
export function displayIdTail(displayId: string | null): string | null {
  if (displayId === null || displayId.length < 4) return null;
  return displayId.slice(-4);
}

/** Frozen account label on a gateway row, or null when the row has no account. */
export function eventAccountLabel(event: EventView): string | null {
  const label = event.account_label;
  return typeof label === "string" && label.length > 0 ? label : null;
}

/**
 * SERVER cell from the event's snapshot fields: upstream server first,
 * then virtual MCP, then `Union` / `Gateway`. Slugs follow the public
 * `/mcp/<slug>` endpoint shape (ADR-005).
 */
export function sourceCell(
  event: EventView,
  servers: Map<string, SourceTarget>,
  vmcps: Map<string, SourceTarget>,
): SourceCell {
  if (event.server_id !== null) {
    const server = servers.get(event.server_id);
    return server
      ? { name: server.name, slug: `/mcp/${server.slug}` }
      : { name: event.server_id, slug: null };
  }
  if (event.vmcp_id !== null) {
    const vmcp = vmcps.get(event.vmcp_id);
    return vmcp
      ? { name: vmcp.name, slug: `/mcp/${vmcp.slug}` }
      : { name: event.vmcp_id, slug: null };
  }
  if (event.endpoint === "union") {
    return { name: "Union", slug: null };
  }
  return { name: "Gateway", slug: null };
}

/** Human label for a source facet bucket (`server:<id>`, `vmcp:<id>`, `union`, `gateway`). */
export function sourceLabel(
  source: string,
  servers: Map<string, SourceTarget>,
  vmcps: Map<string, SourceTarget>,
): string {
  if (source.startsWith("server:")) {
    const id = source.slice("server:".length);
    return servers.get(id)?.name ?? id;
  }
  if (source.startsWith("vmcp:")) {
    const id = source.slice("vmcp:".length);
    return vmcps.get(id)?.name ?? id;
  }
  if (source === "union") return "Union";
  if (source === "gateway") return "Gateway";
  return source;
}

/** Level menu options from the envelope facets (All levels, Error, Warn, Info, Debug). */
export function levelOptions(facets: EventFacets): FilterOption[] {
  const total =
    facets.level.debug + facets.level.info + facets.level.warn + facets.level.error;
  return [
    { value: "", label: "All levels", count: total },
    ...LEVEL_OPTION_ORDER.map((level) => ({
      value: level,
      label: LEVEL_LABELS[level],
      count: facets.level[level],
      level,
    })),
  ];
}

/** Server menu options from the envelope source facets, in envelope order. */
export function sourceOptions(
  facets: EventFacets,
  servers: Map<string, SourceTarget>,
  vmcps: Map<string, SourceTarget>,
): FilterOption[] {
  const total = facets.source.reduce((sum, facet) => sum + facet.count, 0);
  return [
    { value: "", label: "All servers", count: total },
    ...facets.source.map((facet) => ({
      value: facet.source,
      label: sourceLabel(facet.source, servers, vmcps),
      count: facet.count,
    })),
  ];
}

/** Virtual key menu options from the envelope key facets, masked labels only. */
export function keyOptions(facets: EventFacets): FilterOption[] {
  const total = facets.virtual_key.reduce((sum, facet) => sum + facet.count, 0);
  return [
    { value: "", label: "All keys", count: total },
    ...facets.virtual_key.map((facet) => ({
      value: facet.id,
      label: keyMask(facet.display_id),
      count: facet.count,
    })),
  ];
}

/** Account menu options from the envelope account facets, frozen labels in order. */
export function accountOptions(facets: EventFacets): FilterOption[] {
  const accounts = facets.account ?? [];
  const total = accounts.reduce((sum, facet) => sum + facet.count, 0);
  return [
    { value: "", label: "All accounts", count: total },
    ...accounts.map((facet) => ({
      value: facet.id,
      label: facet.label,
      count: facet.count,
    })),
  ];
}

/**
 * Top-bar count: unfiltered `<filtered_total> of <total>` (`10 of 10`,
 * `2 of 10` with Level = Error); with a client-side search `<shown> of
 * <filtered_total>`.
 */
export function topBarCount(
  shown: number,
  filteredTotal: number,
  total: number,
  searching: boolean,
): string {
  return searching ? `${shown} of ${filteredTotal}` : `${filteredTotal} of ${total}`;
}

/** Row accessible name in reading order (`specs/logs.md` → Accessibility). */
export function eventAriaLabel(event: EventView, sourceName: string): string {
  const parts = [
    formatTimeLocal(event.at),
    LEVEL_LABELS[event.level],
    sourceName,
  ];
  const account = eventAccountLabel(event);
  if (account !== null) parts.push(account);
  parts.push(event.message);
  const tail = displayIdTail(event.virtual_key_display_id);
  if (tail !== null) parts.push(`key ending ${tail}`);
  return parts.join(", ");
}

export interface ActiveFilters {
  level: EventLevel | "";
  source: string;
  accountId: string;
  virtualKeyId: string;
}

/**
 * Human description of the active filters and total for the no-match state;
 * repeats each active filter and the day's total (`specs/logs.md` → No-match).
 */
export function noMatchDescription(
  filters: ActiveFilters,
  query: string,
  servers: Map<string, SourceTarget>,
  vmcps: Map<string, SourceTarget>,
  total: number,
  accountLabel: string | null,
  virtualKeyLabel: string | null,
): string {
  const parts: string[] = [];
  if (filters.level !== "") parts.push(`Level ${LEVEL_LABELS[filters.level]}`);
  if (filters.source !== "") {
    parts.push(`Server ${sourceLabel(filters.source, servers, vmcps)}`);
  }
  if (filters.accountId !== "") {
    parts.push(`Account ${accountLabel ?? filters.accountId}`);
  }
  if (filters.virtualKeyId !== "") {
    parts.push(`Virtual key ${virtualKeyLabel ?? filters.virtualKeyId}`);
  }
  if (query.trim().length > 0) parts.push(`search "${query.trim()}"`);
  const subject = parts.length > 0 ? parts.join(" and ") : "the active filters";
  const noun = total === 1 ? "event" : "events";
  return `No events match ${subject}. ${total} ${noun} today.`;
}
