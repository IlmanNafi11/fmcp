import { Info, Plus, ServerOff, SlidersHorizontal } from "lucide-react";
import type { ServerView, TestResult } from "../../../api/servers";
import { CopyEndpointButton } from "./CopyEndpointButton";
import { ServerIcon } from "./ServerIcon";
import { RowActionsMenu } from "./RowActionsMenu";
import {
  authLabel,
  gatewayEndpoint,
  menuCapabilities,
  shortEndpoint,
  statusText,
  statusTone,
  transportLabel,
} from "./display";
import { Button } from "@/components/ui/button";
import { EmptyState } from "@/components/EmptyState";
import { cn } from "@/lib/utils";

export interface RowHandlers {
  onEdit: (server: ServerView) => void;
  onAccounts: (server: ServerView) => void;
  onToggleEnabled: (server: ServerView) => void;
  onTest: (server: ServerView) => void;
  onTools: (server: ServerView) => void;
  onAuthorize: (server: ServerView) => void;
  onDisconnect: (server: ServerView) => void;
  onDelete: (server: ServerView) => void;
}

/** Status line: 6px dot + 12px text; disabled mutes both. */
export function StatusLine({ server }: { server: ServerView }) {
  const tone = statusTone(server.status);
  const at = server.verified_at;
  return (
    <span
      className="inline-flex items-center gap-2 text-xs/[16px]"
      data-testid="server-row-status"
      data-tone={tone}
    >
      <span
        aria-hidden="true"
        className={cn(
          "size-1.5 shrink-0 rounded-full",
          tone === "ok" && "bg-success",
          tone === "busy" && "bg-warning",
          tone === "error" && "bg-destructive",
          tone === "muted" && "bg-faint",
        )}
      />
      <span className={cn(tone === "muted" ? "text-faint" : "text-label")}>
        {statusText(server.status)}
      </span>
      {at !== null ? <span className="sr-only">verified {at}</span> : null}
    </span>
  );
}

/** Transport chip: 22px tall, 6px radius, quiet fill, 11px 500. */
export function TransportChip({ server }: { server: ServerView }) {
  return (
    <span className="inline-flex h-[22px] items-center rounded-md border border-line bg-glass px-2 text-[11px] font-medium text-label">
      {transportLabel(server.transport)}
    </span>
  );
}

/**
 * Desktop row: 64px tall, 20px inline padding, hairline between rows.
 * Columns are the spec's five — NAME (flex 1.2), BASE URL (flex 1.6),
 * TRANSPORT (150px), STATUS (200px), ACTIONS (72px, right aligned).
 * A failed STDIO row keeps its curated `command_detail` under the name at
 * `server-row-status-detail`; the raw `last_error` code is never printed.
 */
export function ServerRow({
  server,
  handlers,
  origin,
  testResult,
  pending,
}: {
  server: ServerView;
  handlers: RowHandlers;
  origin: string;
  testResult: TestResult | undefined;
  pending: boolean;
}) {
  const endpoint = gatewayEndpoint(server, origin);
  const reason =
    server.status.status === "failed"
      ? (server.command_detail ?? server.status.last_error)
      : null;
  return (
    <tr
      className={cn(
        "h-16 border-b border-hairline transition-colors last:border-b-0 hover:bg-glass",
        !server.enabled && "text-faint",
      )}
      data-testid="server-row"
      data-enabled={server.enabled ? "true" : "false"}
    >
      <td className="px-5 py-0">
        <div className="flex items-center gap-3">
          <ServerIcon
            name={server.name}
            slug={server.slug}
            iconUrl={server.icon_url}
            testId="server-row-icon"
          />
          <div className="min-w-0">
            <p
              className="truncate text-sm/[20px] font-medium text-ink"
              data-testid="server-row-name"
            >
              {server.name}
            </p>
            <p className="truncate text-[11px]/[16px] text-faint">
              {authLabel(server.auth_mode)}
              {(server.account_count ?? 1) > 1 ? ` · ${server.account_count} accounts` : ""}
            </p>
            {reason !== null && (
              <p
                className="truncate text-[11px]/[16px] text-destructive"
                data-testid="server-row-status-detail"
              >
                {reason}
              </p>
            )}
          </div>
        </div>
      </td>
      <td className="px-5 py-0">
        <div className="flex items-center gap-2">
          <code
            className="min-w-0 flex-1 truncate font-mono text-xs text-muted"
            data-testid="server-row-base-url"
            title={endpoint}
          >
            {endpoint}
          </code>
          <CopyEndpointButton endpoint={endpoint} name={server.name} />
        </div>
      </td>
      <td className="px-5 py-0">
        <TransportChip server={server} />
      </td>
      <td className="px-5 py-0">
        <StatusLine server={server} />
        {testResult !== undefined && (
          <p className="mt-1 text-[11px]/[16px] text-faint" data-testid="server-test-result">
            Test: {testResult.status.status} · {testResult.tools} tools
          </p>
        )}
      </td>
      <td className="px-5 py-0 text-right">
        <RowActionsMenu
          server={server}
          toolCount={server.status.status === "connected" ? server.status.tools : undefined}
          capabilities={menuCapabilities(server)}
          pending={pending}
          onEdit={() => handlers.onEdit(server)}
          onAccounts={() => handlers.onAccounts(server)}
          onToggleEnabled={() => handlers.onToggleEnabled(server)}
          onTest={() => handlers.onTest(server)}
          onTools={() => handlers.onTools(server)}
          onAuthorize={() => handlers.onAuthorize(server)}
          onDisconnect={() => handlers.onDisconnect(server)}
          onDelete={() => handlers.onDelete(server)}
        />
      </td>
    </tr>
  );
}

/**
 * The panel's table: 40px head of uppercase 11px column labels, then 64px
 * rows. `servers-table` stays the root test id the harness waits for; the
 * head is omitted entirely in the empty state (the panel keeps its own
 * header), which is why `ServersPanel` owns that branch, not this table.
 */
export function ServersTable({
  servers,
  handlers,
  origin,
  testResults,
  pending,
}: {
  servers: ServerView[];
  handlers: RowHandlers;
  origin: string;
  testResults: Record<string, TestResult>;
  pending: boolean;
}) {
  return (
    <table className="w-full table-fixed border-collapse" data-testid="servers-table">
      <thead>
        <tr className="h-10 border-b border-hairline">
          <th
            scope="col"
            className="w-[42.857%] px-5 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Name
          </th>
          <th
            scope="col"
            className="w-[57.143%] px-5 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Base URL
          </th>
          <th
            scope="col"
            className="w-[150px] px-5 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Transport
          </th>
          <th
            scope="col"
            className="w-[200px] px-5 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Status
          </th>
          <th
            scope="col"
            // 72px cell, 20px right padding: "ACTIONS" (51px) does not fit a
            // 32px content box, so the left padding goes and the label
            // right-aligns with the menu button.
            className="w-[72px] whitespace-nowrap pl-0 pr-5 text-right text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Actions
          </th>
        </tr>
      </thead>
      <tbody>
        {servers.map((server) => (
          <ServerRow
            key={server.id}
            server={server}
            handlers={handlers}
            origin={origin}
            testResult={testResults[server.id]}
            pending={pending}
          />
        ))}
      </tbody>
    </table>
  );
}

/**
 * Mobile (390px) form of a row: a stacked card, not a compressed table —
 * head (32px tile, name over a `transport · auth` meta line, more button),
 * then the endpoint with its copy button, then the status line. The card
 * has no transport chip: three labels plus a name plus a button do not fit
 * 358px of content width (spec, "Server card").
 */
export function ServerCard({
  server,
  handlers,
  origin,
  testResult,
  pending,
}: {
  server: ServerView;
  handlers: RowHandlers;
  origin: string;
  testResult: TestResult | undefined;
  pending: boolean;
}) {
  const endpoint = gatewayEndpoint(server, origin);
  return (
    <div
      className={cn(
        "flex flex-col gap-2 border-b border-hairline px-4 py-3 last:border-b-0",
        !server.enabled && "text-faint",
      )}
      data-testid="server-card"
      data-enabled={server.enabled ? "true" : "false"}
    >
      <div className="flex items-start gap-3">
        <ServerIcon
          name={server.name}
          slug={server.slug}
          iconUrl={server.icon_url}
          size={32}
          testId="server-row-icon"
        />
        <div className="min-w-0 flex-1">
          <p
            className="truncate text-sm/[20px] font-medium text-ink"
            data-testid="server-row-name"
          >
            {server.name}
          </p>
          <p className="truncate text-[11px]/[16px] text-faint">
            {transportLabel(server.transport)} · {authLabel(server.auth_mode)}
            {(server.account_count ?? 1) > 1 ? ` · ${server.account_count} accounts` : ""}
          </p>
        </div>
        <RowActionsMenu
          server={server}
          toolCount={server.status.status === "connected" ? server.status.tools : undefined}
          capabilities={menuCapabilities(server)}
          pending={pending}
          onEdit={() => handlers.onEdit(server)}
          onAccounts={() => handlers.onAccounts(server)}
          onToggleEnabled={() => handlers.onToggleEnabled(server)}
          onTest={() => handlers.onTest(server)}
          onTools={() => handlers.onTools(server)}
          onAuthorize={() => handlers.onAuthorize(server)}
          onDisconnect={() => handlers.onDisconnect(server)}
          onDelete={() => handlers.onDelete(server)}
        />
      </div>
      <div className="flex items-center gap-2 pl-11">
        <code
          className="min-w-0 flex-1 truncate font-mono text-[11px] text-muted"
          data-testid="server-row-base-url"
          title={endpoint}
        >
          {shortEndpoint(endpoint)}
        </code>
        <CopyEndpointButton endpoint={endpoint} name={server.name} size={28} />
      </div>
      <div className="pl-11">
        <StatusLine server={server} />
        {testResult !== undefined && (
          <p className="mt-1 text-[11px]/[16px] text-faint" data-testid="server-test-result">
            Test: {testResult.status.status} · {testResult.tools} tools
          </p>
        )}
      </div>
    </div>
  );
}

/**
 * Empty panel body: illustration tile (64px, dashed second slot so it
 * reads as "nothing plugged in yet"), title, body, the primary action and
 * the hint, on the centred margins layout. The action duplicates Add
 * server on purpose; both run the same handler.
 */
export function ServersEmpty({ onAdd }: { onAdd: () => void }) {
  return (
    <EmptyState
      layout="margins"
      data-testid="servers-empty"
      tileClassName="gap-1.5 text-faint"
      icon={
        <>
          <ServerOff className="size-7" strokeWidth={1.25} aria-hidden="true" />
          <span
            className="size-7 rounded-lg border border-dashed border-white/18"
            aria-hidden="true"
          />
        </>
      }
      title="No servers yet"
      description="Connect your first MCP server to expose its tools through the gateway. Canva, Notion, Linear and any custom HTTP or SSE endpoint work."
      bodyClassName="sm:w-[340px]"
      action={
        <Button
          type="button"
          onClick={onAdd}
          data-testid="servers-empty-add"
          className="mt-6 h-10 rounded-lg px-4 text-[13px] font-medium sm:h-9"
        >
          <Plus className="size-3" aria-hidden="true" />
          Add your first server
        </Button>
      }
      hint={
        <>
          <Info className="size-3 shrink-0" aria-hidden="true" />
          Servers added here become available to every virtual key.
        </>
      }
    />
  );
}

/**
 * Panel header: 52px (48px on mobile), "All servers" plus a count badge,
 * and the sort control, which drops to 40% opacity when there is nothing
 * to sort.
 */
export function PanelHeader({ total }: { total: number }) {
  const empty = total === 0;
  return (
    <div className="flex h-12 shrink-0 items-center justify-between border-b border-hairline px-4 sm:h-[52px] sm:px-5">
      <div className="flex items-center gap-2">
        <h2 className="text-sm/[20px] font-semibold text-ink">All servers</h2>
        <span
          className="inline-flex h-5 items-center rounded-md bg-glass-strong px-1.5 text-[11px] font-medium text-muted"
          data-testid="servers-count-badge"
        >
          {total}
        </span>
      </div>
      <span
        className={cn(
          "inline-flex items-center gap-1 text-xs/[16px] text-faint",
          empty && "opacity-40",
        )}
        aria-hidden={empty}
      >
        <SlidersHorizontal className="size-3" aria-hidden="true" />
        Name
      </span>
    </div>
  );
}
