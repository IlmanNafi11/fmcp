import { useQuery } from "@tanstack/react-query";
import { api } from "./client.ts";

/**
 * Typed client for `GET /api/dashboard/summary` (contracts §24): the four
 * stat cards read live registry state and today's gateway telemetry, polled
 * every 10 s.
 */

export interface ServersCard {
  total: number;
  healthy: number;
  degraded: number;
}

export interface VirtualMcpCard {
  total: number;
  tools: number;
  upstreams: number;
}

export interface VirtualKeysCard {
  total: number;
  expiring_this_week: number;
}

export interface RequestsTodayCard {
  total: number;
  p95_ms: number | null;
  errors: number;
  error_rate: number;
}

export interface DashboardSummary {
  servers: ServersCard;
  virtual_mcp: VirtualMcpCard;
  virtual_keys: VirtualKeysCard;
  requests_today: RequestsTodayCard;
}

export const DASHBOARD_SUMMARY_QUERY_KEY = ["dashboard-summary"] as const;
export const DASHBOARD_POLL_MS = 10_000;

/** Dashboard stat card values, refreshed every 10 s. */
export function useDashboardSummary() {
  return useQuery<DashboardSummary>({
    queryKey: DASHBOARD_SUMMARY_QUERY_KEY,
    queryFn: () => api<DashboardSummary>("/api/dashboard/summary"),
    refetchInterval: DASHBOARD_POLL_MS,
  });
}
