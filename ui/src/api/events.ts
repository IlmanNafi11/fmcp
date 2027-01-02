import { useEffect, useRef, useState } from "react";
import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { api } from "./client.ts";

/**
 * Typed client for `GET /api/events` (contracts §23).
 *
 * The response is the day envelope: newest-first `items` for one UTC day,
 * exact `total`/`filtered_total` counts and cross-filtered facet options for
 * the Level, Server, Account and Virtual key menus. The list polls every 10 s, or
 * every 5 s while the Logs tail is Live.
 */

export type EventLevel = "debug" | "info" | "warn" | "error";
export type EventKind = "lifecycle" | "gateway";
export type EventEndpoint = "server" | "vmcp" | "union";
export type EventOutcome = "ok" | "error";

/** One `EventView` row; fields absent on lifecycle rows are `null`. */
export interface EventView {
  id: number;
  at: string;
  level: EventLevel;
  kind: EventKind;
  server_id: string | null;
  vmcp_id: string | null;
  endpoint: EventEndpoint | null;
  virtual_key_id: string | null;
  virtual_key_display_id: string | null;
  /** Selected upstream account on gateway rows; null on lifecycle rows. */
  account_id: string | null;
  /** Frozen account display-name snapshot captured at emit time. */
  account_label: string | null;
  duration_ms: number | null;
  outcome: EventOutcome | null;
  message: string;
  detail: string | null;
}

export interface LevelFacets {
  debug: number;
  info: number;
  warn: number;
  error: number;
}

export interface SourceFacet {
  source: string;
  count: number;
}

export interface VirtualKeyFacet {
  id: string;
  display_id: string;
  count: number;
}

export interface AccountFacet {
  id: string;
  label: string;
  count: number;
}

export interface EventFacets {
  level: LevelFacets;
  source: SourceFacet[];
  virtual_key: VirtualKeyFacet[];
  account: AccountFacet[];
}

export interface EventsEnvelope {
  day: string;
  total: number;
  filtered_total: number;
  items: EventView[];
  facets: EventFacets;
}

export interface EventFilters {
  level?: EventLevel | "";
  /** Source bucket: `server:<id>`, `vmcp:<id>`, `union` or `gateway`. */
  source?: string;
  virtualKeyId?: string;
  accountId?: string;
  limit?: number;
  day?: string;
}

export interface UseEventsOptions {
  /** Poll every 5 s while the tail is live; 10 s otherwise. Default true. */
  live?: boolean;
  /**
   * Freeze the displayed envelope at the pause moment while polling keeps
   * running; `pendingCount` then reports rows that arrived since.
   */
  paused?: boolean;
}

export type UseEventsResult = UseQueryResult<EventsEnvelope> & {
  /** Rows newer than the frozen envelope while paused; 0 otherwise. */
  pendingCount: number;
};

export const EVENTS_QUERY_KEY = ["events"] as const;
export const LIVE_POLL_MS = 5_000;
export const IDLE_POLL_MS = 10_000;

/** Path for the events envelope; empty filters are omitted, never sent blank. */
export function eventsPath(filters: EventFilters): string {
  const params = new URLSearchParams({
    limit: String(filters.limit ?? 100),
  });
  if (filters.level) params.set("level", filters.level);
  if (filters.source) params.set("source", filters.source);
  if (filters.virtualKeyId) params.set("virtual_key_id", filters.virtualKeyId);
  if (filters.accountId) params.set("account_id", filters.accountId);
  if (filters.day) params.set("day", filters.day);
  return `/api/events?${params.toString()}`;
}

/** Event envelope, newest first, auto-refreshed (5 s live, 10 s idle). */
export function useEvents(
  filters: EventFilters,
  options: UseEventsOptions = {},
): UseEventsResult {
  const { live = true, paused = false } = options;
  const query = useQuery<EventsEnvelope>({
    queryKey: [
      ...EVENTS_QUERY_KEY,
      filters.level ?? "",
      filters.source ?? "",
      filters.virtualKeyId ?? "",
      filters.accountId ?? "",
      filters.limit ?? 100,
      filters.day ?? "",
    ],
    queryFn: () => api<EventsEnvelope>(eventsPath(filters)),
    refetchInterval: live ? LIVE_POLL_MS : IDLE_POLL_MS,
  });

  // Pause freezes the visible envelope; polling continues so the tail can
  // count new rows without moving what the reader is looking at.
  const [frozen, setFrozen] = useState<EventsEnvelope | null>(null);
  const wasPaused = useRef(paused);
  useEffect(() => {
    if (paused && !wasPaused.current) {
      setFrozen(query.data ?? null);
    } else if (!paused && wasPaused.current) {
      setFrozen(null);
    }
    wasPaused.current = paused;
  }, [paused, query.data]);

  if (!paused || frozen === null || query.data === undefined) {
    return { ...query, pendingCount: 0 };
  }
  const seen = new Set(frozen.items.map((item) => item.id));
  const pendingCount = query.data.items.filter(
    (item) => !seen.has(item.id),
  ).length;
  return { ...query, data: frozen, pendingCount };
}
