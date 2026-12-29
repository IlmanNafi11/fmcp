import type { DashboardSummary } from "../../../api/dashboard";
import { cn } from "@/lib/utils";

/** Locale-formatted integer (`18,402`). */
export function formatCount(value: number): string {
  return value.toLocaleString("en-US");
}

/**
 * Meta line for Requests today: `p95 38ms · 0.02% errors`, or
 * `p95 — · 0.00% errors` when `p95_ms` is null (empty day).
 */
export function requestsMeta(p95Ms: number | null, errorRate: number): string {
  const p95 = p95Ms === null ? "—" : `${Math.round(p95Ms)}ms`;
  return `p95 ${p95} · ${(errorRate * 100).toFixed(2)}% errors`;
}

export interface StatCardModel {
  id: string;
  label: string;
  value: string;
  meta: string;
}

/** Four stat card values/metas from the §24 summary; `null` while loading. */
export function statCardModels(summary: DashboardSummary | undefined): StatCardModel[] {
  if (summary === undefined) {
    return [
      { id: "servers", label: "Servers", value: "—", meta: "—" },
      { id: "virtual-mcp", label: "Virtual MCP", value: "—", meta: "—" },
      { id: "virtual-keys", label: "Virtual Keys", value: "—", meta: "—" },
      { id: "requests-today", label: "Requests today", value: "—", meta: "p95 — · 0.00% errors" },
    ];
  }
  return [
    {
      id: "servers",
      label: "Servers",
      value: formatCount(summary.servers.total),
      meta: `${summary.servers.healthy} healthy · ${summary.servers.degraded} degraded`,
    },
    {
      id: "virtual-mcp",
      label: "Virtual MCP",
      value: formatCount(summary.virtual_mcp.total),
      meta: `tools across ${summary.virtual_mcp.upstreams} upstreams`,
    },
    {
      id: "virtual-keys",
      label: "Virtual Keys",
      value: formatCount(summary.virtual_keys.total),
      meta: `${summary.virtual_keys.expiring_this_week} expiring this week`,
    },
    {
      id: "requests-today",
      label: "Requests today",
      value: formatCount(summary.requests_today.total),
      meta: requestsMeta(summary.requests_today.p95_ms, summary.requests_today.error_rate),
    },
  ];
}

/**
 * Dashboard stat cards (`design-project/docs/design/specs/dashboard.md`):
 * four equal cards (label 13px, value 28px, meta 12px), 2×2 grid at 390px
 * and one row above 1024px. The browser renders server-computed fields only.
 */
export function StatCards({
  summary,
  className,
}: {
  summary: DashboardSummary | undefined;
  className?: string;
}) {
  return (
    <div
      data-testid="dashboard-stats"
      className={cn("grid grid-cols-2 gap-[10px] sm:gap-4 lg:grid-cols-4", className)}
    >
      {statCardModels(summary).map((card) => (
        <div
          key={card.id}
          data-testid={`dashboard-stat-${card.id}`}
          className="flex min-w-0 flex-col gap-1.5 rounded-xl border border-line bg-panel p-3 sm:gap-2 sm:p-4"
        >
          <p className="text-xs/[16px] text-muted sm:text-[13px]/[18px]">{card.label}</p>
          <p
            className="text-[24px]/[28px] font-medium tracking-[-0.5px] text-ink sm:text-[28px]/[34px] sm:tracking-normal"
            data-testid={`dashboard-stat-${card.id}-value`}
          >
            {card.value}
          </p>
          <p
            className="truncate text-[11px]/[16px] text-faint sm:text-xs/[16px]"
            data-testid={`dashboard-stat-${card.id}-meta`}
            title={card.meta}
          >
            {card.meta}
          </p>
        </div>
      ))}
    </div>
  );
}
