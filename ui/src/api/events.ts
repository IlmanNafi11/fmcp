import { useQuery } from "@tanstack/react-query";
import { api } from "./client.ts";

/**
 * Typed client for `GET /api/events` (plan 04 task 4 / T26).
 *
 * The page polls every 10 s so supervisor lifecycle changes show up
 * without a manual refresh; filters are query params the handler
 * validates (`limit` default 100/max 1000, `server_id`, `level`).
 */

export type EventLevel = "info" | "warn" | "error";

/** `GET /api/events` element: one persisted supervisor event. */
export interface EventView {
  id: number;
  at: string;
  level: EventLevel;
  server_id: string | null;
  message: string;
  detail: string | null;
}

export interface EventFilters {
  serverId?: string;
  level?: string;
  limit?: number;
}

export const EVENTS_QUERY_KEY = ["events"] as const;

/** Path for the events list; empty filters are omitted, never sent blank. */
export function eventsPath(filters: EventFilters): string {
  const params = new URLSearchParams({
    limit: String(filters.limit ?? 100),
  });
  if (filters.serverId) params.set("server_id", filters.serverId);
  if (filters.level) params.set("level", filters.level);
  return `/api/events?${params.toString()}`;
}

/** Event list, newest first, auto-refreshed every 10 s. */
export function useEvents(filters: EventFilters) {
  return useQuery<EventView[]>({
    queryKey: [...EVENTS_QUERY_KEY, filters.serverId ?? "", filters.level ?? ""],
    queryFn: () => api<EventView[]>(eventsPath(filters)),
    refetchInterval: 10_000,
  });
}
