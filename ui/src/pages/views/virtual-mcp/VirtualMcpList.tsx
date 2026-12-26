import { Info, Plus, SlidersHorizontal } from "lucide-react";
import type { VmcpView } from "../../../api/virtual";
import { CopyEndpointButton } from "../servers/CopyEndpointButton";
import { shortEndpoint } from "../servers/display";
import { ActionsMenu } from "./ActionsMenu";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export interface VmcpRowHandlers {
  onUpdate: (vmcp: VmcpView) => void;
  onView: (vmcp: VmcpView) => void;
  onToggleEnabled: (vmcp: VmcpView) => void;
  onDelete: (vmcp: VmcpView) => void;
}

/**
 * The gateway endpoint of one virtual MCP: the API's `base_url` when
 * configured, else the same `<origin>/mcp/<slug>` path built on the
 * deployment origin (architecture building-blocks direction rule: the UI
 * never prints `/virtual/<slug>`).
 */
export function vmcpEndpoint(vmcp: Pick<VmcpView, "base_url" | "slug">, origin: string): string {
  if (vmcp.base_url !== null && vmcp.base_url.length > 0) return vmcp.base_url;
  return `${origin.replace(/\/+$/, "")}/mcp/${vmcp.slug}`;
}

function serverCountLabel(count: number): string {
  return `${count} ${count === 1 ? "server" : "servers"}`;
}

function toolCountLabel(vmcp: Pick<VmcpView, "tools_exposed" | "tools_total">): string {
  return `${vmcp.tools_exposed} of ${vmcp.tools_total}`;
}

/**
 * The 28px (desktop) / 32px (card) tile before a row's name: the
 * layered-nodes glyph on a neutral tile (`specs/virtual-mcp.md` → Name,
 * `components.md` → stacked endpoint card), drawn from Straye
 * `Virtual MCP / Desktop` (two stacked rounded cards, 15px at 28px tile).
 * An endpoint has no icon of its own, so it never borrows an upstream's
 * mark — a letter monogram there reads as a different product. Disabled
 * rows mute the glyph.
 */
function VmcpTile({ vmcp, size }: { vmcp: VmcpView; size: 28 | 32 }) {
  const glyph = size === 32 ? 16 : 15;
  return (
    <span
      aria-hidden="true"
      data-testid="vmcp-row-icon"
      className={cn(
        "flex shrink-0 items-center justify-center rounded-lg border border-white/10 bg-white/[0.05]",
        size === 32 ? "size-8" : "size-7 rounded-[7px]",
      )}
    >
      <svg
        width={glyph}
        height={glyph}
        viewBox="0 0 16 16"
        fill="none"
        className={vmcp.enabled ? "text-label" : "text-faint"}
      >
        <rect x="2" y="2.5" width="12" height="4.5" rx="1.4" stroke="currentColor" strokeWidth="1.3" />
        <rect x="2" y="9" width="12" height="4.5" rx="1.4" stroke="currentColor" strokeWidth="1.3" />
        <circle cx="4.6" cy="4.75" r="0.9" fill="currentColor" />
        <circle cx="4.6" cy="11.25" r="0.9" fill="currentColor" />
      </svg>
    </span>
  );
}

/** Status: 6px dot + 12px/16px label; disabled mutes both, never colour alone. */
export function VmcpStatus({ vmcp }: { vmcp: Pick<VmcpView, "enabled"> }) {
  return (
    <span
      className="inline-flex items-center gap-2 text-xs/[16px]"
      data-testid="vmcp-row-status"
      data-tone={vmcp.enabled ? "enabled" : "disabled"}
    >
      <span
        aria-hidden="true"
        className={cn("size-1.5 shrink-0 rounded-full", vmcp.enabled ? "bg-success" : "bg-faint")}
      />
      <span className={vmcp.enabled ? "text-label" : "text-faint"}>
        {vmcp.enabled ? "Enabled" : "Disabled"}
      </span>
    </span>
  );
}

/** Desktop row: 64px tall, 20px inline padding, hairline between rows. */
export function VmcpRow({
  vmcp,
  origin,
  handlers,
  pending,
}: {
  vmcp: VmcpView;
  origin: string;
  handlers: VmcpRowHandlers;
  pending: boolean;
}) {
  const endpoint = vmcpEndpoint(vmcp, origin);
  return (
    <tr
      className={cn(
        "h-16 border-b border-hairline transition-colors last:border-b-0 hover:bg-glass",
        !vmcp.enabled && "text-faint",
      )}
      data-testid="vmcp-row"
      data-enabled={vmcp.enabled ? "true" : "false"}
    >
      <td className="px-5 py-0">
        <div className="flex items-center gap-3">
          <VmcpTile vmcp={vmcp} size={28} />
          <div className="min-w-0">
            <p
              className="truncate text-sm/[20px] font-medium text-ink"
              data-testid="vmcp-row-name"
              title={vmcp.name}
            >
              {vmcp.name}
            </p>
            <p className="truncate text-[11px]/[16px] text-faint">
              {serverCountLabel(vmcp.server_count)}
            </p>
          </div>
        </div>
      </td>
      <td className="px-5 py-0">
        <div className="flex items-center gap-2">
          <code
            className="min-w-0 flex-1 truncate font-mono text-xs text-muted"
            data-testid="vmcp-row-endpoint"
            title={endpoint}
          >
            {endpoint}
          </code>
          <CopyEndpointButton endpoint={endpoint} name={vmcp.name} />
        </div>
      </td>
      <td className="px-5 py-0">
        <span
          className="font-mono text-[13px]/[18px] text-label"
          data-testid="vmcp-row-tools"
        >
          {vmcp.enabled ? toolCountLabel(vmcp) : null}
        </span>
      </td>
      <td className="px-5 py-0">
        <VmcpStatus vmcp={vmcp} />
      </td>
      <td className="px-5 py-0 text-right">
        <ActionsMenu
          vmcp={vmcp}
          pending={pending}
          onUpdate={() => handlers.onUpdate(vmcp)}
          onView={() => handlers.onView(vmcp)}
          onToggleEnabled={() => handlers.onToggleEnabled(vmcp)}
          onDelete={() => handlers.onDelete(vmcp)}
        />
      </td>
    </tr>
  );
}

/**
 * The panel table: 40px head with the spec's five labels and column tracks
 * (Name 1.1fr, Endpoint 1.95fr, Tools 140, Status 190, Actions 72), then
 * 64px rows. Omitted entirely in the empty state.
 */
export function VmcpTable({
  vmcps,
  origin,
  handlers,
  pending,
}: {
  vmcps: VmcpView[];
  origin: string;
  handlers: VmcpRowHandlers;
  pending: boolean;
}) {
  return (
    <table className="w-full table-fixed border-collapse" data-testid="vmcps-table">
      <colgroup>
        <col style={{ width: "calc((100% - 402px) * 0.36)" }} />
        <col style={{ width: "calc((100% - 402px) * 0.64)" }} />
        <col style={{ width: "140px" }} />
        <col style={{ width: "190px" }} />
        <col style={{ width: "72px" }} />
      </colgroup>
      <thead>
        <tr className="h-10 border-b border-hairline">
          <th
            scope="col"
            className="px-5 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Name
          </th>
          <th
            scope="col"
            className="px-5 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Endpoint
          </th>
          <th
            scope="col"
            className="px-5 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Tools
          </th>
          <th
            scope="col"
            className="px-5 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Status
          </th>
          <th
            scope="col"
            className="whitespace-nowrap pl-0 pr-5 text-right text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint"
          >
            Actions
          </th>
        </tr>
      </thead>
      <tbody>
        {vmcps.map((vmcp) => (
          <VmcpRow
            key={vmcp.id}
            vmcp={vmcp}
            origin={origin}
            handlers={handlers}
            pending={pending}
          />
        ))}
      </tbody>
    </table>
  );
}

/**
 * 390px card (spec → Endpoint card): 12px 16px padding, head with the 32px
 * tile, name, a meta line merging the server count and tool count, the
 * status line, and the 32px more button; then the shortened URL row with
 * its 28px copy button. A disabled card drops the tool count entirely.
 */
export function VmcpCard({
  vmcp,
  origin,
  handlers,
  pending,
}: {
  vmcp: VmcpView;
  origin: string;
  handlers: VmcpRowHandlers;
  pending: boolean;
}) {
  const endpoint = vmcpEndpoint(vmcp, origin);
  const meta = vmcp.enabled
    ? `${serverCountLabel(vmcp.server_count)} · ${toolCountLabel(vmcp)} tools`
    : serverCountLabel(vmcp.server_count);
  return (
    <div
      className={cn(
        "flex flex-col gap-[10px] border-b border-hairline px-4 py-3 last:border-b-0",
        !vmcp.enabled && "text-faint",
      )}
      data-testid="vmcp-card"
      data-enabled={vmcp.enabled ? "true" : "false"}
    >
      <div className="flex items-start gap-3">
        <VmcpTile vmcp={vmcp} size={32} />
        <div className="min-w-0 flex-1">
          <p
            className="truncate text-sm/[20px] font-medium text-ink"
            data-testid="vmcp-row-name"
            title={vmcp.name}
          >
            {vmcp.name}
          </p>
          <p className="mt-0.5 truncate text-[11px]/[16px] text-faint" data-testid="vmcp-card-meta">
            {meta}
          </p>
        </div>
        <VmcpStatus vmcp={vmcp} />
        <ActionsMenu
          vmcp={vmcp}
          pending={pending}
          onUpdate={() => handlers.onUpdate(vmcp)}
          onView={() => handlers.onView(vmcp)}
          onToggleEnabled={() => handlers.onToggleEnabled(vmcp)}
          onDelete={() => handlers.onDelete(vmcp)}
        />
      </div>
      <div className="flex items-center gap-2 pl-11">
        <code
          className="min-w-0 flex-1 truncate font-mono text-[11px] text-muted"
          data-testid="vmcp-row-endpoint"
          title={endpoint}
        >
          {shortEndpoint(endpoint)}
        </code>
        <CopyEndpointButton endpoint={endpoint} name={vmcp.name} size={28} />
      </div>
    </div>
  );
}

/**
 * Empty panel body: 64px illustration tile (two stacked bars, the top solid
 * and the lower dashed, so it reads as "nothing bundled yet"), title, body
 * capped at 300px, the primary action and the hint, separated by the spec's
 * 20/8/24/16 spacers.
 */
export function VirtualMcpEmpty({ onCreate }: { onCreate: () => void }) {
  return (
    <div
      className="flex flex-1 flex-col items-center justify-center px-4 py-12 text-center sm:py-16"
      data-testid="vmcps-empty"
    >
      <div className="flex size-16 flex-col items-center justify-center gap-1.5 rounded-2xl border border-line bg-glass">
        <span className="h-2 w-7 rounded-full bg-muted" aria-hidden="true" />
        <span
          className="h-2 w-7 rounded-full border border-dashed border-white/18"
          aria-hidden="true"
        />
      </div>
      <h2 className="mt-5 text-base/[24px] font-semibold text-ink">No virtual MCPs yet</h2>
      <p className="mt-2 w-[300px] max-w-full text-[13px]/[20px] text-muted">
        Compose upstream servers under one endpoint, pick which tools it exposes, and turn it off
        without touching its grants.
      </p>
      <Button
        type="button"
        onClick={onCreate}
        data-testid="vmcps-empty-add"
        className="mt-6 h-10 rounded-lg px-4 text-[13px] font-medium sm:h-9"
      >
        <Plus className="size-3" aria-hidden="true" />
        Create a virtual MCP
      </Button>
      <p className="mt-4 flex items-center gap-1.5 text-xs/[16px] text-faint">
        <Info className="size-3 shrink-0" aria-hidden="true" />
        Virtual MCPs added here become available to every virtual key.
      </p>
    </div>
  );
}

/** Panel header: 52px (48px on mobile), "All virtual MCPs", badge, sort. */
export function PanelHeader({ total }: { total: number }) {
  const empty = total === 0;
  return (
    <div
      className="flex h-12 shrink-0 items-center justify-between border-b border-hairline px-4 sm:h-[52px] sm:px-5"
      data-testid="vmcps-panel-header"
    >
      <div className="flex items-center gap-2">
        <h2 className="text-sm/[20px] font-semibold text-ink">All virtual MCPs</h2>
        <span
          className="inline-flex h-5 items-center rounded-md bg-glass-strong px-1.5 text-[11px] font-medium text-muted"
          data-testid="vmcps-count-badge"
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
