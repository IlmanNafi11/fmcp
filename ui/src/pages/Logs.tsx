import { useState } from "react";
import { useEvents, type EventLevel, type EventView } from "../api/events";
import { useServers } from "../api/servers";
import { EmptyState } from "@/components/EmptyState";
import { LoadingState } from "@/components/LoadingState";
import { Alert } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";

/**
 * Logs page (plan 04 task 4 / T26): supervisor event log, newest first.
 *
 * Filters by server (registry id) and level; the list auto-refreshes
 * every 10 s via `useEvents`. Server names resolve from the registry
 * list; events for deleted servers show the raw id.
 *
 * Radix Select cannot hold an empty-string item value, so the
 * "all" filters use the `__all__` sentinel and map back to "".
 */
const ALL = "__all__";

const LEVEL_BADGE: Record<EventLevel, "success" | "warning" | "destructive" | "secondary"> = {
  debug: "secondary",
  info: "success",
  warn: "warning",
  error: "destructive",
};

function LevelBadge({ level }: { level: EventLevel }) {
  return (
    <Badge variant={LEVEL_BADGE[level]} data-testid="log-row-level">
      {level}
    </Badge>
  );
}

export function Logs() {
  const [serverId, setServerId] = useState("");
  const [level, setLevel] = useState<EventLevel | "">("");
  const { data: servers } = useServers();
  const { data: envelope, isPending, isError, error } = useEvents({ level });
  const events = envelope?.items ?? [];

  const serverName = (id: string | null): string => {
    if (!id) return "—";
    return servers?.find((s) => s.id === id)?.name ?? id;
  };

  return (
    <section>
      <h1 className="text-2xl font-semibold">Logs</h1>

      <div className="mt-4 flex flex-wrap items-center gap-2">
        <div className="flex items-center gap-2">
          <Label htmlFor="logs-filter-server">Server</Label>
          <Select
            value={serverId === "" ? ALL : serverId}
            onValueChange={(value) => setServerId(value === ALL ? "" : value)}
          >
            <SelectTrigger id="logs-filter-server" data-testid="logs-filter-server" className="w-48">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL}>All servers</SelectItem>
              {(servers ?? []).map((server) => (
                <SelectItem key={server.id} value={server.id}>
                  {server.name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="flex items-center gap-2">
          <Label htmlFor="logs-filter-level">Level</Label>
          <Select
            value={level === "" ? ALL : level}
            onValueChange={(value) => setLevel(value === ALL ? "" : (value as EventLevel))}
          >
            <SelectTrigger id="logs-filter-level" data-testid="logs-filter-level" className="w-40">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL}>All levels</SelectItem>
              <SelectItem value="debug">debug</SelectItem>
              <SelectItem value="info">info</SelectItem>
              <SelectItem value="warn">warn</SelectItem>
              <SelectItem value="error">error</SelectItem>
            </SelectContent>
          </Select>
        </div>
      </div>

      {isPending ? (
        <LoadingState variant="table" rows={4} data-testid="logs-loading" className="mt-6" />
      ) : isError ? (
        <Alert variant="destructive" role="alert" data-testid="logs-load-error" className="mt-6">
          Could not load events: {error instanceof Error ? error.message : "unknown error"}
        </Alert>
      ) : envelope && envelope.items.length === 0 ? (
        <EmptyState
          data-testid="logs-empty"
          className="mt-6"
          title="No events"
          description="No events match the current filters."
        />
      ) : (
        <div className="mt-6">
          <Table data-testid="logs-table">
            <TableHeader>
              <TableRow>
                <TableHead>Time</TableHead>
                <TableHead>Level</TableHead>
                <TableHead>Server</TableHead>
                <TableHead>Message</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {events.map((event: EventView) => (
                <TableRow key={event.id}>
                  <TableCell className="whitespace-nowrap text-muted">{event.at}</TableCell>
                  <TableCell>
                    <LevelBadge level={event.level} />
                  </TableCell>
                  <TableCell data-testid="log-row-server">{serverName(event.server_id)}</TableCell>
                  <TableCell>
                    {event.message}
                    {event.detail && (
                      <span className="ml-2 text-xs text-muted" data-testid="log-row-detail">
                        {event.detail}
                      </span>
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}
    </section>
  );
}
