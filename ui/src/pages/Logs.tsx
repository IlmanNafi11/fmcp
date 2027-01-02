import { useCallback, useMemo, useState } from "react";
import { useEvents, type EventFilters, type EventLevel } from "../api/events";
import { useServers } from "../api/servers";
import { useVirtualKeys, useVmcps } from "../api/virtual";
import { LogsList } from "./views/logs/LogsList";
import type { ActiveFilters, SourceTarget } from "./views/logs/display";

/**
 * Logs page (`design-project/docs/design/specs/logs.md`, contracts §23):
 * feeds the day envelope from `GET /api/events` into the Logs screen and
 * owns the four filter axis values plus the Live tail toggle. The server
 * computes totals and facet counts; the list only narrows loaded rows by
 * the client-side message search.
 */
export function Logs() {
  const [filters, setFilters] = useState<ActiveFilters>({
    level: "",
    source: "",
    accountId: "",
    virtualKeyId: "",
  });
  const [live, setLive] = useState(true);

  const { data: servers } = useServers();
  const { data: vmcps } = useVmcps();
  const { data: keys } = useVirtualKeys({ refetchInterval: false });

  const eventFilters: EventFilters = {
    level: filters.level,
    source: filters.source,
    accountId: filters.accountId,
    virtualKeyId: filters.virtualKeyId,
  };
  const { data: envelope, isPending, isError, error, pendingCount } = useEvents(eventFilters, {
    live,
    paused: !live,
  });

  const onFilterChange = useCallback(
    (axis: "level" | "source" | "account" | "key", value: string) => {
      setFilters((current) => {
        if (axis === "level") return { ...current, level: value as EventLevel | "" };
        if (axis === "source") return { ...current, source: value };
        if (axis === "account") return { ...current, accountId: value };
        return { ...current, virtualKeyId: value };
      });
    },
    [],
  );

  const onClearFilters = useCallback(() => {
    setFilters({ level: "", source: "", accountId: "", virtualKeyId: "" });
  }, []);

  const serverTargets = useMemo<SourceTarget[]>(
    () => (servers ?? []).map((server) => ({ id: server.id, slug: server.slug, name: server.name })),
    [servers],
  );
  const vmcpTargets = useMemo<SourceTarget[]>(
    () => (vmcps ?? []).map((vmcp) => ({ id: vmcp.id, slug: vmcp.slug, name: vmcp.name })),
    [vmcps],
  );
  const keyStatus = useMemo(
    () => (keys === undefined ? undefined : new Map(keys.map((key) => [key.id, key.status]))),
    [keys],
  );

  return (
    <LogsList
      envelope={envelope}
      servers={serverTargets}
      vmcps={vmcpTargets}
      keyStatus={keyStatus}
      filters={filters}
      onFilterChange={onFilterChange}
      onClearFilters={onClearFilters}
      live={live}
      onLiveChange={setLive}
      pendingCount={pendingCount}
      isPending={isPending}
      isError={isError}
      errorMessage={error instanceof Error ? error.message : null}
    />
  );
}
