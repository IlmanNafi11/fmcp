import { useState } from "react";
import { Link } from "react-router";
import { Plus, Search } from "lucide-react";
import { useDashboardSummary } from "../api/dashboard";
import { StatCards } from "./views/dashboard/StatCards";
import { ConnectPanel } from "./views/dashboard/ConnectPanel";

/**
 * Dashboard page (`design-project/docs/design/specs/dashboard.md`,
 * `contracts.md` §24): 64px top bar (`Dashboard`, 240×36 search, `Add
 * server` linking to `/servers`), four stat cards fed by
 * `GET /api/dashboard/summary` (polled every 10 s), and the Connect panel
 * with the four config blocks.
 */
export function Dashboard() {
  const [query, setQuery] = useState("");
  const summary = useDashboardSummary();

  return (
    <div className="flex h-[calc(100vh-4rem)] flex-col" data-testid="dashboard-page">
      <header
        className="flex h-[54px] shrink-0 items-center justify-between gap-3 border-b border-line px-4 sm:h-16 sm:px-8"
        data-testid="dashboard-top-bar"
      >
        <h1 className="text-lg/[24px] font-semibold tracking-[-0.2px] text-ink sm:text-xl/[28px] sm:tracking-[-0.3px]">
          Dashboard
        </h1>
        <div className="flex items-center gap-2 sm:gap-3">
          <div className="relative hidden sm:block">
            <Search
              className="pointer-events-none absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-faint"
              aria-hidden="true"
            />
            <input
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              data-testid="dashboard-search"
              aria-label="Search dashboard"
              placeholder="Search…"
              className="h-9 w-[240px] rounded-lg border border-line bg-glass pl-9 pr-3 text-[13px]/[18px] text-ink placeholder:text-faint focus-visible:border-white/24 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            />
          </div>
          <Link
            to="/servers"
            data-testid="dashboard-add-server"
            className="console-glass inline-flex h-11 items-center gap-1.5 rounded-[10px] px-3 text-[13px]/[18px] font-medium text-white transition-colors hover:[background-image:linear-gradient(180deg,rgb(255_255_255/0.16)_0%,rgb(255_255_255/0.07)_100%)] sm:h-9 sm:rounded-lg"
          >
            <Plus className="size-3" aria-hidden="true" />
            <span className="hidden sm:inline">Add server</span>
            <span className="sm:hidden">Add</span>
          </Link>
        </div>
      </header>

      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-3.5 py-3.5 sm:gap-6 sm:p-8 md:overflow-hidden">
        {summary.isError ? (
          <p
            role="alert"
            data-testid="dashboard-error"
            className="text-xs/[16px] text-destructive"
          >
            Could not load the dashboard summary:{" "}
            {summary.error instanceof Error ? summary.error.message : "unknown error"}
          </p>
        ) : null}
        <StatCards summary={summary.data} />
        <ConnectPanel />
      </div>
    </div>
  );
}
