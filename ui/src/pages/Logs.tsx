import { useState } from "react";
import { useEvents, type EventLevel, type EventView } from "../api/events";
import { useServers } from "../api/servers";

/**
 * Logs page (plan 04 task 4 / T26): supervisor event log, newest first.
 *
 * Filters by server (registry id) and level; the list auto-refreshes
 * every 10 s via `useEvents`. Server names resolve from the registry
 * list; events for deleted servers show the raw id.
 */

const LEVEL_BADGE: Record<EventLevel, string> = {
  info: "bg-emerald-100 text-emerald-800",
  warn: "bg-amber-100 text-amber-800",
  error: "bg-red-100 text-red-800",
};

function LevelBadge({ level }: { level: EventLevel }) {
  return (
    <span
      className={`inline-block rounded px-2 py-0.5 text-xs font-medium ${LEVEL_BADGE[level]}`}
      data-testid="log-row-level"
    >
      {level}
    </span>
  );
}

export function Logs() {
  const [serverId, setServerId] = useState("");
  const [level, setLevel] = useState("");
  const { data: servers } = useServers();
  const { data: events, isPending, isError, error } = useEvents({ serverId, level });

  const serverName = (id: string | null): string => {
    if (!id) return "—";
    return servers?.find((s) => s.id === id)?.name ?? id;
  };

  return (
    <section>
      <h1 className="text-2xl font-semibold">Logs</h1>

      <div className="mt-4 flex flex-wrap gap-2">
        <label className="flex items-center gap-2 text-sm">
          Server
          <select
            data-testid="logs-filter-server"
            value={serverId}
            onChange={(e) => setServerId(e.target.value)}
            className="rounded-md border border-line px-2 py-1.5 text-sm"
          >
            <option value="">All servers</option>
            {(servers ?? []).map((server) => (
              <option key={server.id} value={server.id}>
                {server.name}
              </option>
            ))}
          </select>
        </label>
        <label className="flex items-center gap-2 text-sm">
          Level
          <select
            data-testid="logs-filter-level"
            value={level}
            onChange={(e) => setLevel(e.target.value)}
            className="rounded-md border border-line px-2 py-1.5 text-sm"
          >
            <option value="">All levels</option>
            <option value="info">info</option>
            <option value="warn">warn</option>
            <option value="error">error</option>
          </select>
        </label>
      </div>

      {isPending ? (
        <p className="mt-4 text-sm text-muted" data-testid="logs-loading">
          Loading events…
        </p>
      ) : isError ? (
        <p
          data-testid="logs-load-error"
          role="alert"
          className="mt-4 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700"
        >
          Could not load events: {error instanceof Error ? error.message : "unknown error"}
        </p>
      ) : events && events.length === 0 ? (
        <p className="mt-4 text-sm text-muted" data-testid="logs-empty">
          No events match the current filters.
        </p>
      ) : (
        <div className="mt-4 overflow-x-auto">
          <table className="w-full text-left text-sm" data-testid="logs-table">
            <thead>
              <tr className="border-b border-line text-muted">
                <th className="py-2 pr-4 font-medium">Time</th>
                <th className="py-2 pr-4 font-medium">Level</th>
                <th className="py-2 pr-4 font-medium">Server</th>
                <th className="py-2 font-medium">Message</th>
              </tr>
            </thead>
            <tbody>
              {(events ?? []).map((event: EventView) => (
                <tr key={event.id} className="border-b border-line align-top">
                  <td className="whitespace-nowrap py-2 pr-4 text-muted">{event.at}</td>
                  <td className="py-2 pr-4">
                    <LevelBadge level={event.level} />
                  </td>
                  <td className="py-2 pr-4" data-testid="log-row-server">
                    {serverName(event.server_id)}
                  </td>
                  <td className="py-2">
                    {event.message}
                    {event.detail && (
                      <span className="ml-2 text-xs text-muted" data-testid="log-row-detail">
                        {event.detail}
                      </span>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
