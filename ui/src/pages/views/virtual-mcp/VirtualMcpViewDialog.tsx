import { useState } from "react";
import type { VmcpServerView, VmcpView } from "../../../api/virtual";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { DialogShell } from "@/components/ui/dialog";
import { ServerIcon } from "../servers/ServerIcon";
import { cn } from "@/lib/utils";

/**
 * Read-only View dialog (`docs/design/specs/virtual-mcp.md` → View
 * dialog): 720×558 surface over a scrim that closes on click (nothing is
 * dirty). Header subtitle `Read-only view · <n> servers · <exposed> of
 * <total> tools exposed`, an endpoint strip with the status dot, one card
 * per attached account in attach order with Included chips and a 196px
 * Excluded list, and a footer with Close and Update. It renders only from
 * the `GET /api/virtual-mcp/{id}/view` response — it never writes and
 * never re-implements the exposed-tool matcher.
 */

const INCLUDED_PREVIEW = 8;
const EXCLUDED_PREVIEW = 5;

function endpointFor(vmcp: VmcpView, origin: string): string {
  if (vmcp.base_url !== null && vmcp.base_url.length > 0) return vmcp.base_url;
  return `${origin.replace(/\/+$/, "")}/mcp/${vmcp.slug}`;
}

function cardSlug(server: VmcpServerView): string {
  const accountId = typeof server.account_id === "string" ? server.account_id : "";
  return accountId.length > 0 ? `${server.server_id}-${accountId}` : server.server_id;
}

function accountName(server: VmcpServerView): string {
  return typeof server.account_name === "string" ? server.account_name : "";
}

function serverLabel(server: VmcpServerView): string {
  const name = accountName(server);
  return name.length > 0 ? `${server.server_name} · ${name}` : server.server_name;
}

function CardHead({
  server,
  allIncluded,
  showAccount,
}: {
  server: VmcpServerView;
  allIncluded: boolean;
  showAccount: boolean;
}) {
  const name = accountName(server);
  const handle = typeof server.account_handle === "string" ? server.account_handle : "";
  const title =
    showAccount && name.length > 0
      ? handle.length > 0
        ? `${server.server_name} · ${name} (${handle})`
        : `${server.server_name} · ${name}`
      : server.server_name;
  return (
    <div className="flex items-center gap-2 border-b border-hairline px-3 py-[10px]">
      <ServerIcon name={server.server_name} slug={server.server_slug} size={18} />
      <span
        className="min-w-0 truncate text-xs/[16px] font-medium text-ink"
        title={title}
        data-testid="vmcp-view-card-name"
      >
        {server.server_name}
        {showAccount && name.length > 0 ? (
          <span className="font-normal text-muted"> · {name}</span>
        ) : null}
      </span>
      {server.status === "ready" ? (
        <>
          <span className="shrink-0 font-mono text-[10px]/[14px] text-faint">
            {server.tools_total} tools
          </span>
          <span className="ml-auto flex shrink-0 items-center gap-2 font-mono text-[10px]/[14px] text-muted">
            <span className="inline-flex items-center gap-1 text-success">
              <span aria-hidden="true">●</span>
              {server.included.length} included
            </span>
            {!allIncluded ? (
              <span className="inline-flex items-center gap-1 text-destructive">
                <span aria-hidden="true">●</span>
                {server.excluded.length} excluded
              </span>
            ) : null}
          </span>
        </>
      ) : null}
    </div>
  );
}

function IncludedColumn({ server }: { server: VmcpServerView }) {
  const [expanded, setExpanded] = useState(false);
  const allIncluded = server.excluded.length === 0;
  const label = serverLabel(server);
  if (server.included.length === 0) {
    return (
      <div className="min-w-0 flex-1" role="group" aria-label={`Included tools — ${label}`}>
        <p className="text-[9px]/[12px] font-semibold uppercase tracking-[0.06em] text-success">
          Included
        </p>
        <p className="mt-1.5 text-[11px]/[16px] text-faint">No tools exposed</p>
      </div>
    );
  }
  const shown = expanded ? server.included : server.included.slice(0, INCLUDED_PREVIEW);
  const hidden = server.included.length - shown.length;
  return (
    <div className="min-w-0 flex-1" role="group" aria-label={`Included tools — ${label}`}>
      <p className="text-[9px]/[12px] font-semibold uppercase tracking-[0.06em] text-success">
        Included
      </p>
      <div className="mt-1.5 flex flex-wrap gap-1">
        {shown.map((name) => (
          <span
            key={name}
            title={name}
            className="inline-flex h-5 max-w-full items-center truncate rounded border border-line bg-white/[0.04] px-1.5 font-mono text-[10px]/[14px] text-label"
            data-testid="vmcp-view-included-chip"
          >
            {name}
          </span>
        ))}
        {hidden > 0 ? (
          <button
            type="button"
            data-testid="vmcp-view-included-more"
            aria-expanded={expanded}
            onClick={() => setExpanded(true)}
            className="inline-flex h-5 items-center rounded border border-dashed border-white/20 px-1.5 font-mono text-[10px]/[14px] text-muted hover:text-ink"
          >
            +{hidden} more
          </button>
        ) : null}
      </div>
      {allIncluded && expanded && server.included.length > INCLUDED_PREVIEW ? (
        <button
          type="button"
          aria-expanded={expanded}
          onClick={() => setExpanded(false)}
          className="mt-1 font-mono text-[10px] text-muted underline underline-offset-2 hover:text-ink"
        >
          Show fewer
        </button>
      ) : null}
    </div>
  );
}

function ExcludedColumn({ server }: { server: VmcpServerView }) {
  const [expanded, setExpanded] = useState(false);
  if (server.excluded.length === 0) return null;
  const shown = expanded
    ? server.excluded
    : server.excluded.slice(0, EXCLUDED_PREVIEW);
  const hidden = server.excluded.length - shown.length;
  return (
    <div
      role="group"
      aria-label={`Excluded tools — ${serverLabel(server)}`}
      className="w-[196px] shrink-0 border-l border-hairline pl-3"
    >
      <p className="text-[9px]/[12px] font-semibold uppercase tracking-[0.06em] text-destructive">
        Excluded
      </p>
      <ul className="mt-1.5 flex flex-col gap-0.5">
        {shown.map((name) => (
          <li
            key={name}
            title={name}
            className="flex h-5 items-center truncate rounded bg-white/[0.02] px-1.5 font-mono text-[10px]/[14px] text-muted"
            data-testid="vmcp-view-excluded-row"
          >
            <span className="truncate">{name}</span>
          </li>
        ))}
        {hidden > 0 ? (
          <li>
            <button
              type="button"
              data-testid="vmcp-view-excluded-more"
              aria-expanded={expanded}
              onClick={() => setExpanded(true)}
              className="h-5 w-full rounded px-1.5 text-left font-mono text-[10px] text-muted underline underline-offset-2 hover:text-ink"
            >
              Show {hidden} more
            </button>
          </li>
        ) : null}
      </ul>
    </div>
  );
}

function ServerCard({
  server,
  multiAccount,
  onRetry,
}: {
  server: VmcpServerView;
  multiAccount: boolean;
  onRetry: () => void;
}) {
  const allIncluded = server.status === "ready" && server.excluded.length === 0;
  const name = accountName(server);
  const showAccount = multiAccount || (name.length > 0 && name !== server.server_name);
  return (
    <li
      role="listitem"
      aria-label={serverLabel(server)}
      data-testid={`vmcp-view-card-${cardSlug(server)}`}
      data-account-id={typeof server.account_id === "string" ? server.account_id : undefined}
      data-status={server.status}
      className="rounded-[10px] border border-line bg-white/[0.02]"
    >
      <CardHead server={server} allIncluded={allIncluded} showAccount={showAccount} />
      {server.status === "unavailable" ? (
        <p className="px-3 py-[10px] text-[11px]/[16px] text-muted" data-testid="vmcp-view-unavailable">
          Tools unavailable — the server did not answer{" "}
          <button
            type="button"
            data-testid="vmcp-view-retry"
            onClick={onRetry}
            className="text-label underline underline-offset-2 hover:text-ink"
          >
            Retry
          </button>
        </p>
      ) : (
        <div className="flex gap-3 px-3 py-[10px]">
          <IncludedColumn server={server} />
          {allIncluded ? null : <ExcludedColumn server={server} />}
        </div>
      )}
    </li>
  );
}

export function VirtualMcpViewDialog({
  title,
  vmcp,
  servers,
  origin,
  isPending,
  isError,
  error,
  onRetry,
  onUpdate,
  onClose,
}: {
  /** Row name so the header does not flicker while the view loads. */
  title: string;
  /** Header data from the `view` response; null while it loads. */
  vmcp: VmcpView | null;
  servers: VmcpServerView[];
  origin: string;
  isPending: boolean;
  isError: boolean;
  error: string | null;
  onRetry: () => void;
  onUpdate: () => void;
  onClose: () => void;
}) {
  const name = vmcp?.name ?? title;
  const serverCount = vmcp
    ? (vmcp.server_count ?? new Set(servers.map((server) => server.server_id)).size)
    : 0;
  const multiAccount = vmcp?.account_count !== undefined && vmcp.account_count > serverCount;
  const subtitle = vmcp
    ? `Read-only view · ${serverCount} ${serverCount === 1 ? "server" : "servers"}${
        multiAccount && vmcp.account_count !== undefined
          ? ` · ${vmcp.account_count} ${vmcp.account_count === 1 ? "account" : "accounts"}`
          : ""
      } · ${vmcp.tools_exposed} of ${vmcp.tools_total} tools exposed`
    : "Read-only view";
  return (
    <DialogShell
      title={name.length > 0 ? name : "Virtual MCP"}
      subtitle={
        <p className="-mt-0.5 text-[13px]/[18px] text-muted" data-testid="vmcp-view-subtitle">
          {subtitle}
        </p>
      }
      testId="vmcp-view-modal"
      onClose={onClose}
      closeFirst
      titleClassName="leading-[24px] tracking-[-0.2px]"
      panelClassName="flex h-[558px] max-h-[calc(100dvh-32px)] w-full max-w-[720px] flex-col gap-0 overflow-hidden rounded-2xl border-white/10 bg-elevated p-0"
      headerClassName="shrink-0 px-6 pt-[22px] pb-4"
    >
      {isPending ? (
        <div className="px-6 py-6" data-testid="vmcp-view-loading">
          <p className="text-sm text-muted">Loading tools…</p>
        </div>
      ) : isError ? (
        <div className="px-6 py-6" data-testid="vmcp-view-error">
          <Alert variant="destructive" role="alert">
            Could not load the view: {error ?? "unknown error"}
          </Alert>
          <button
            type="button"
            className="mt-2 text-xs text-muted underline underline-offset-4 hover:text-ink"
            onClick={onRetry}
          >
            Retry
          </button>
        </div>
      ) : vmcp !== null ? (
        <>
          {/* Endpoint strip: 24px insets, one line with ellipsis, status at right. */}
          <div className="shrink-0 px-6">
            <div
              className="flex h-9 items-center gap-2 rounded-lg border border-line bg-white/[0.02] px-3"
              data-testid="vmcp-view-endpoint"
            >
              <code
                className="min-w-0 flex-1 truncate font-mono text-xs/[16px] text-muted"
                title={endpointFor(vmcp, origin)}
              >
                {endpointFor(vmcp, origin)}
              </code>
              <span
                className="inline-flex shrink-0 items-center gap-2 text-xs/[16px]"
                data-testid="vmcp-view-status"
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    "size-1.5 rounded-full",
                    vmcp.enabled ? "bg-success" : "bg-faint",
                  )}
                />
                <span className={vmcp.enabled ? "text-label" : "text-faint"}>
                  {vmcp.enabled ? "Enabled" : "Disabled"}
                </span>
              </span>
            </div>
          </div>

          {/* Cards wrap: 16px above, 12px between cards, 16px below. */}
          <div className="min-h-0 flex-1 overflow-y-auto px-6 py-4">
            {servers.length === 0 ? (
              <p className="text-[13px] text-muted" data-testid="vmcp-view-empty">
                No servers attached to this virtual MCP.
              </p>
            ) : (
              <ul className="flex flex-col gap-3" role="list" data-testid="vmcp-view-cards">
                {servers.map((server) => (
                  <ServerCard
                    key={`${server.server_id}:${typeof server.account_id === "string" ? server.account_id : ""}`}
                    server={server}
                    multiAccount={multiAccount}
                    onRetry={onRetry}
                  />
                ))}
              </ul>
            )}
          </div>

          <div className="flex shrink-0 items-center justify-between gap-3 border-t border-white/[0.08] px-6 py-[14px]">
            <p className="text-[11px]/[16px] text-faint">
              What this endpoint exposes right now.
            </p>
            <div className="flex items-center gap-2">
              <Button type="button" variant="outline" data-testid="vmcp-view-close" onClick={onClose}>
                Close
              </Button>
              <Button
                type="button"
                data-testid="vmcp-view-update"
                onClick={onUpdate}
                className="bg-ink text-black hover:bg-ink/90"
              >
                Update
              </Button>
            </div>
          </div>
        </>
      ) : null}
    </DialogShell>
  );
}
