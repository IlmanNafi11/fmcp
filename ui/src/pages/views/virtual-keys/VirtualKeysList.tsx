import { useState } from "react";
import {
  ChevronDown,
  KeyRound,
  Lock,
  Plus,
  Search,
} from "lucide-react";
import type { VirtualKeyView } from "../../../api/virtual";
import { keyMask } from "../../../api/virtual";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { ActionsMenu } from "./ActionsMenu";
import { chipFit } from "./chips";

/**
 * Virtual Keys list (`design-project/docs/design/specs/virtual-keys.md`):
 * 64px top bar (title, `<filtered> of <total>`, 240×36 search, `New key`),
 * 52px panel header (`All virtual keys`, count badge, sort), 8-column
 * table at 64px rows, 390px key cards, and the desktop/mobile empty states.
 *
 * Status comes from the server's `status` field (never parsed from
 * timestamps), the mask is `fmk_` + 12 bullets + the display label's tail
 * (never token material, ADR-008), and the row renders **no copy control**
 * — the one-time Created dialog is the only copy surface.
 *
 * Search matches the key name and its `display_id` label only, never the
 * bullet mask string.
 */

/** Minimal server / virtual MCP labels the grant chips resolve to. */
export interface KeyTargetOption {
  id: string;
  name: string;
}

export interface VirtualKeyRowHandlers {
  onCreate: () => void;
  onViewGrants: (row: VirtualKeyView) => void;
  onRotate: (row: VirtualKeyView) => void;
  onEdit: (row: VirtualKeyView) => void;
  onRevoke: (row: VirtualKeyView) => void;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** `12 Dec` (no year) in UTC, or null for an absent/invalid timestamp. */
export function keyDayText(iso: string | null): string | null {
  if (iso === null) return null;
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return null;
  return `${date.getUTCDate()} ${MONTHS[date.getUTCMonth()]}`;
}

/** `2026` in UTC, or empty for an absent/invalid timestamp. */
export function keyYearText(iso: string | null): string {
  if (iso === null) return "";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  return String(date.getUTCFullYear());
}

/** `<owner email> · <rotation note>`, or the legacy `migration · no owner`. */
export function keyOwnerMeta(row: VirtualKeyView): string {
  if (row.created_by_email === null) return "migration · no owner";
  const note = row.rotation_count > 0 ? `rotated ${row.rotation_count}×` : "not rotated";
  return `${row.created_by_email} · ${note}`;
}

/** Search predicate: key name or `display_id` label only (never the mask). */
export function keyMatchesQuery(row: VirtualKeyView, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (needle.length === 0) return true;
  return (
    row.name.toLowerCase().includes(needle) ||
    row.display_id.toLowerCase().includes(needle)
  );
}

const STATUS_LABEL: Record<VirtualKeyView["status"], string> = {
  active: "Active",
  expired: "Expired",
  revoked: "Revoked",
};

/** Dot + word; colour is never the only signal. */
export function KeyStatus({ status }: { status: VirtualKeyView["status"] }) {
  return (
    <span
      className="inline-flex items-center gap-1.5"
      data-testid="virtual-key-row-status"
      data-status={status}
    >
      <span
        aria-hidden="true"
        className={cn(
          "size-1.5 shrink-0 rounded-full",
          status === "active"
            ? "bg-success"
            : status === "expired"
              ? "bg-faint"
              : "bg-destructive",
        )}
      />
      <span className={cn("text-xs/[16px]", status === "active" ? "text-label" : "text-muted")}>
        {STATUS_LABEL[status]}
      </span>
    </span>
  );
}

function KeyTile() {
  return (
    <span
      aria-hidden="true"
      data-testid="virtual-key-row-icon"
      className="flex size-7 shrink-0 items-center justify-center rounded-[7px] border border-white/10 bg-white/5"
    >
      <KeyRound className="size-3.5 text-label" strokeWidth={1.75} aria-hidden="true" />
    </span>
  );
}

/**
 * Grant chips (`specs/virtual-keys.md` → MCP servers / Virtual MCPs cells,
 * drawn from Straye `Virtual Keys / Desktop`): 20px chips at a 4px gap,
 * as many as the cell holds, then a dashed `+<n>` for the rest. A cell
 * too narrow for even one whole label keeps that label and clips it, so
 * the row stays one line and never reaches into the next column.
 *
 * A chip keeps its label on one line — the design's chip has no ellipsis,
 * and a half-cut "GitH…" reads as a different name.
 */
function GrantChips({
  ids,
  targets,
  className,
  width,
}: {
  ids: string[];
  targets: Map<string, string>;
  className?: string;
  /** Cell width in px, the budget for whole chips. */
  width: number;
}) {
  if (ids.length === 0) {
    return <span className="text-[11px]/[16px] text-faint">None</span>;
  }
  const labels = ids.map((id) => targets.get(id) ?? "Removed");
  const { shown, extra } = chipFit(labels, width);
  return (
    <span
      className={cn("flex min-w-0 items-center gap-1 overflow-hidden", className)}
      data-testid="virtual-key-grant-chips"
    >
      {shown.map((label) => {
        return (
          <span
            key={label}
            title={label}
            data-testid="virtual-key-grant-chip"
            className="flex h-5 shrink-0 items-center whitespace-nowrap rounded-[5px] border border-white/[0.08] bg-white/[0.03] px-1.5 text-[10px]/[14px] text-label"
          >
            {label}
          </span>
        );
      })}
      {extra > 0 ? (
        <span
          data-testid="virtual-key-grant-overflow"
          className="flex h-5 shrink-0 items-center rounded-[5px] border border-dashed border-white/[0.14] px-1.5 text-[10px]/[14px] text-faint"
        >
          +{extra}
        </span>
      ) : null}
    </span>
  );
}

/** Desktop row: 64px tall, hairline between rows, 20px inline padding. */
function KeyRow({
  row,
  servers,
  vmcps,
  handlers,
  pending,
}: {
  row: VirtualKeyView;
  servers: Map<string, string>;
  vmcps: Map<string, string>;
  handlers: VirtualKeyRowHandlers;
  pending: boolean;
}) {
  const mask = keyMask(row.display_id);
  const revoked = row.status === "revoked";
  const createdDay = keyDayText(row.created_at) ?? row.created_at;
  const createdYear = keyYearText(row.created_at);
  const expiresDay = row.expires_at === null ? "Never" : (keyDayText(row.expires_at) ?? row.expires_at);
  const expiresYear = row.expires_at === null ? "" : keyYearText(row.expires_at);
  const meta = keyOwnerMeta(row);
  return (
    <tr
      data-testid="virtual-key-row"
      data-status={row.status}
      className="h-16 border-b border-hairline transition-colors last:border-b-0 hover:bg-glass"
    >
      <td className="py-0 pl-5 pr-0">
        <div className="flex min-w-0 items-center gap-2.5">
          <KeyTile />
          <div className="flex min-w-0 flex-col gap-0.5">
            <p
              className={cn(
                "truncate text-sm/[20px] font-medium",
                revoked ? "text-muted" : "text-ink",
              )}
              data-testid="virtual-key-row-name"
              title={row.name}
            >
              {row.name}
            </p>
            <p
              className="truncate text-[11px]/[16px] text-faint"
              data-testid="virtual-key-row-meta"
              title={meta}
            >
              {meta}
            </p>
          </div>
        </div>
      </td>
      <td className="py-0 pr-4">
        <p
          className="truncate font-mono text-xs/[16px] text-muted"
          data-testid="virtual-key-row-mask"
          title={mask}
          aria-label={mask}
        >
          {mask}
        </p>
      </td>
      <td className="w-[96px] py-0">
        <div className="flex flex-col gap-px" data-testid="virtual-key-row-created">
          <span className="text-xs/[16px] text-label">{createdDay}</span>
          <span className="text-[11px]/[16px] text-faint">{createdYear}</span>
        </div>
      </td>
      <td className="w-[96px] py-0">
        <div className="flex flex-col gap-px" data-testid="virtual-key-row-expires">
          <span className={cn("text-xs/[16px]", row.expires_at === null ? "text-faint" : "text-label")}>
            {expiresDay}
          </span>
          <span className="text-[11px]/[16px] text-faint">{expiresYear}</span>
        </div>
      </td>
      <td className="w-[104px] py-0">
        <KeyStatus status={row.status} />
      </td>
      <td className="w-[132px] py-0" data-testid="virtual-key-row-servers">
        <GrantChips
          ids={row.grants_summary.server_ids}
          targets={servers}
          className="w-[132px]"
          width={132}
        />
      </td>
      <td className="w-[150px] py-0" data-testid="virtual-key-row-vmcps">
        <GrantChips
          ids={row.grants_summary.vmcp_ids}
          targets={vmcps}
          className="w-[150px]"
          width={150}
        />
      </td>
      <td className="w-[72px] py-0 pr-5 text-right">
        <ActionsMenu
          row={row}
          pending={pending}
          onViewGrants={() => handlers.onViewGrants(row)}
          onRotate={() => handlers.onRotate(row)}
          onEdit={() => handlers.onEdit(row)}
          onRevoke={() => handlers.onRevoke(row)}
        />
      </td>
    </tr>
  );
}

/**
 * The panel table: 40px head with the spec's eight labels and column
 * tracks (Name 1.15, Key 1.05, Created 96, Expires 96, Status 104, MCP
 * servers 132, Virtual MCPs 150, Actions 72), then 64px rows. Omitted
 * entirely in the empty state.
 */
export function VirtualKeysTable({
  keys,
  servers,
  vmcps,
  handlers,
  pending,
}: {
  keys: VirtualKeyView[];
  servers: KeyTargetOption[];
  vmcps: KeyTargetOption[];
  handlers: VirtualKeyRowHandlers;
  pending: boolean;
}) {
  const serverMap = new Map(servers.map((option) => [option.id, option.name]));
  const vmcpMap = new Map(vmcps.map((option) => [option.id, option.name]));
  const headCell = "px-0 text-left text-[11px]/[16px] font-medium uppercase tracking-[0.06em] text-faint";
  return (
    <table className="w-full table-fixed border-collapse" data-testid="virtual-keys-table">
      <colgroup>
        {/* Name 1.15 : Key 1.05. Chrome drops calc() lengths on <col>, so
            the ratio is expressed as percentages of the table width; the
            fixed tracks below then take their 650px and the two flexible
            tracks share the rest in that ratio. */}
        <col style={{ width: "52.27%" }} />
        <col style={{ width: "47.73%" }} />
        <col style={{ width: "96px" }} />
        <col style={{ width: "96px" }} />
        <col style={{ width: "104px" }} />
        <col style={{ width: "132px" }} />
        <col style={{ width: "150px" }} />
        <col style={{ width: "72px" }} />
      </colgroup>
      <thead>
        <tr className="h-10 border-b border-hairline">
          <th scope="col" className={cn(headCell, "pl-5")}>
            Name
          </th>
          <th scope="col" className={cn(headCell, "pr-4")}>
            Key
          </th>
          <th scope="col" className={headCell}>
            Created
          </th>
          <th scope="col" className={headCell}>
            Expires
          </th>
          <th scope="col" className={headCell}>
            Status
          </th>
          <th scope="col" className={headCell}>
            MCP servers
          </th>
          <th scope="col" className={headCell}>
            Virtual MCPs
          </th>
          <th scope="col" className={cn(headCell, "whitespace-nowrap pr-5 text-right")}>
            Actions
          </th>
        </tr>
      </thead>
      <tbody>
        {keys.map((row) => (
          <KeyRow
            key={row.id}
            row={row}
            servers={serverMap}
            vmcps={vmcpMap}
            handlers={handlers}
            pending={pending}
          />
        ))}
      </tbody>
    </table>
  );
}

/**
 * 390px key card (measured 175–181px): line 1 tile + name/meta + 32px more
 * button, line 2 the shortened mask, line 3 CREATED / EXPIRES / status,
 * lines 4–5 labelled grant-chip rows. No copy control, dates drop the year.
 */
export function VirtualKeyCard({
  row,
  servers,
  vmcps,
  handlers,
  pending,
}: {
  row: VirtualKeyView;
  servers: KeyTargetOption[];
  vmcps: KeyTargetOption[];
  handlers: VirtualKeyRowHandlers;
  pending: boolean;
}) {
  const revoked = row.status === "revoked";
  const createdDay = keyDayText(row.created_at) ?? row.created_at;
  const expiresDay = row.expires_at === null ? "Never" : (keyDayText(row.expires_at) ?? row.expires_at);
  const meta = keyOwnerMeta(row);
  const serverMap = new Map(servers.map((option) => [option.id, option.name]));
  const vmcpMap = new Map(vmcps.map((option) => [option.id, option.name]));
  const label = "w-[78px] shrink-0 text-[9px] font-semibold uppercase leading-[14px] tracking-[0.06em] text-faint";
  return (
    <div
      data-testid="virtual-key-card"
      data-status={row.status}
      className="flex flex-col border-b border-hairline px-4 py-4 last:border-b-0"
    >
      <div className="flex items-center gap-2.5">
        <KeyTile />
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <p
            className={cn(
              "truncate text-sm/[20px] font-medium",
              revoked ? "text-muted" : "text-ink",
            )}
            data-testid="virtual-key-row-name"
            title={row.name}
          >
            {row.name}
          </p>
          <p
            className="truncate text-[11px]/[16px] text-faint"
            data-testid="virtual-key-row-meta"
            title={meta}
          >
            {meta}
          </p>
        </div>
        <ActionsMenu
          row={row}
          pending={pending}
          onViewGrants={() => handlers.onViewGrants(row)}
          onRotate={() => handlers.onRotate(row)}
          onEdit={() => handlers.onEdit(row)}
          onRevoke={() => handlers.onRevoke(row)}
        />
      </div>

      <div className="flex min-h-[28px] items-center gap-2 pt-2.5">
        <span
          className="truncate font-mono text-[11px]/[16px] text-muted"
          data-testid="virtual-key-row-mask"
          title={keyMask(row.display_id)}
        >
          {`fmk_••••…${row.display_id.slice(-4)}`}
        </span>
      </div>

      <div className="flex items-center gap-2.5 pt-2">
        <span className="flex shrink-0 items-baseline gap-[5px]">
          <span className={label}>Created</span>
          <span className="whitespace-nowrap text-xs/[16px] text-label">{createdDay}</span>
        </span>
        <span className="flex shrink-0 items-baseline gap-[5px]">
          <span className={label}>Expires</span>
          <span
            className={cn(
              "whitespace-nowrap text-xs/[16px]",
              row.expires_at === null ? "text-faint" : "text-label",
            )}
          >
            {expiresDay}
          </span>
        </span>
        <KeyStatus status={row.status} />
      </div>

      <div className="flex flex-col gap-1.5 pt-2.5">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className={label}>MCP servers</span>
          <GrantChips
            ids={row.grants_summary.server_ids}
            targets={serverMap}
            className="min-w-0 flex-1"
            width={120}
          />
        </div>
        <div className="flex min-w-0 items-center gap-1.5">
          <span className={label}>Virtual MCPs</span>
          <GrantChips
            ids={row.grants_summary.vmcp_ids}
            targets={vmcpMap}
            className="min-w-0 flex-1"
            width={132}
          />
        </div>
      </div>
    </div>
  );
}

/**
 * Empty panel body: 64px illustration tile, title, body capped at 300px
 * (360px desktop), the primary action and the hint, separated by the
 * spec's 20/8/24/16 spacers.
 */
export function VirtualKeysEmpty({ onCreate }: { onCreate: () => void }) {
  return (
    <div
      className="flex flex-1 flex-col items-center px-4 pb-11 pt-12 text-center sm:justify-center sm:py-10"
      data-testid="virtual-keys-empty"
    >
      <div className="flex size-16 shrink-0 items-center justify-center rounded-2xl border border-line bg-glass">
        <KeyRound className="size-7 text-faint" strokeWidth={1.6} aria-hidden="true" />
      </div>
      <div className="h-5 shrink-0" aria-hidden="true" />
      <h2 className="text-base/[24px] font-semibold text-ink">No virtual keys yet</h2>
      <div className="h-2 shrink-0" aria-hidden="true" />
      <p className="max-w-[300px] text-[13px]/[20px] text-muted sm:max-w-[360px]">
        Create a key to call your endpoints from Claude Code, Cursor, VS Code or Codex. Each key
        decides which servers and which virtual MCPs it can reach.
      </p>
      <div className="h-6 shrink-0" aria-hidden="true" />
      <Button
        type="button"
        onClick={onCreate}
        data-testid="virtual-keys-empty-add"
        className="h-10 rounded-[10px] px-4 text-[13px]/[18px] font-medium sm:h-9 sm:rounded-lg sm:px-3.5"
      >
        <Plus className="size-3" aria-hidden="true" />
        Create your first key
      </Button>
      <div className="h-4 shrink-0" aria-hidden="true" />
      <p className="flex items-center gap-1.5 text-xs/[16px] text-faint">
        <Lock className="size-3 shrink-0" aria-hidden="true" />
        A key is shown once, right after you create it.
      </p>
    </div>
  );
}

/** Panel header: 52px (48px mobile), `All virtual keys`, badge, dimmed-able sort. */
export function VirtualKeysPanelHeader({ total }: { total: number }) {
  const empty = total === 0;
  return (
    <div
      className="flex h-12 shrink-0 items-center justify-between border-b border-hairline px-4 sm:h-[52px] sm:px-5"
      data-testid="virtual-keys-panel-header"
    >
      <div className="flex items-center gap-2">
        <h2 className="text-sm/[20px] font-semibold text-ink">All virtual keys</h2>
        <span
          className="inline-flex h-5 items-center rounded-md bg-glass-strong px-[7px] text-[11px]/[16px] font-medium text-muted"
          data-testid="virtual-keys-count-badge"
        >
          {total}
        </span>
      </div>
      <span
        className={cn(
          "inline-flex items-center gap-1.5 text-xs/[16px] text-faint",
          empty && "opacity-40",
        )}
        aria-hidden={empty}
        data-testid="virtual-keys-sort"
      >
        <span className="hidden sm:inline">Name</span>
        <ChevronDown className="size-2.5" aria-hidden="true" />
      </span>
    </div>
  );
}

/**
 * The whole Virtual Keys screen surface below the Layout shell: top bar,
 * panel, table/cards/empty/no-match/loading/error. Owns only the search
 * text; every write goes through `handlers` to the page.
 */
export function VirtualKeysList({
  keys,
  servers,
  vmcps,
  handlers,
  isPending,
  isError,
  errorMessage,
  actionError = null,
  pending = false,
}: {
  keys: VirtualKeyView[];
  servers: KeyTargetOption[];
  vmcps: KeyTargetOption[];
  handlers: VirtualKeyRowHandlers;
  isPending?: boolean;
  isError?: boolean;
  errorMessage?: string | null;
  /** Page-level mutation failure shown above the panel. */
  actionError?: string | null;
  pending?: boolean;
}) {
  const [query, setQuery] = useState("");
  const total = keys.length;
  const shown = keys.filter((row) => keyMatchesQuery(row, query));
  return (
    <div className="flex h-[calc(100vh-4rem)] flex-col">
      <header className="flex h-[54px] shrink-0 items-center justify-between gap-3 border-b border-line px-4 sm:h-16 sm:px-8">
        <div className="flex min-w-0 items-baseline gap-2.5">
          <h1 className="text-lg/[24px] font-semibold tracking-[-0.2px] text-ink sm:text-xl/[28px] sm:tracking-[-0.3px]">
            Virtual Keys
          </h1>
          <span className="text-[13px]/[18px] text-faint" data-testid="virtual-keys-count">
            {shown.length} of {total}
          </span>
        </div>
        <div className="flex items-center gap-2 sm:gap-3">
          <div className="relative hidden sm:block">
            <Search
              className="pointer-events-none absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-faint"
              aria-hidden="true"
            />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              data-testid="virtual-keys-search"
              aria-label="Search keys"
              placeholder="Search keys…"
              className="h-9 w-[240px] rounded-lg border border-line bg-glass pl-9 pr-3 text-[13px]/[18px] text-ink placeholder:text-faint focus-visible:border-white/24 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            />
          </div>
          <button
            type="button"
            data-testid="virtual-keys-add"
            onClick={handlers.onCreate}
            className="console-glass inline-flex h-11 items-center gap-1.5 rounded-[10px] px-3.5 text-[13px]/[18px] font-medium text-white transition-colors hover:[background-image:linear-gradient(180deg,rgb(255_255_255/0.16)_0%,rgb(255_255_255/0.07)_100%)] sm:h-9 sm:rounded-lg"
          >
            <Plus className="size-3" aria-hidden="true" />
            New key
          </button>
        </div>
      </header>

      <div className="flex min-h-0 flex-1 flex-col gap-3 px-3.5 py-3.5 sm:p-8">
        {actionError !== null ? (
          <Alert variant="destructive" role="alert" data-testid="virtual-keys-action-error">
            {actionError}
          </Alert>
        ) : null}
        <section
          className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border border-line bg-panel"
          aria-label="Virtual keys"
          aria-busy={isPending === true}
        >
          <VirtualKeysPanelHeader total={total} />
          {isPending ? (
            <div className="flex flex-1 items-center justify-center" data-testid="virtual-keys-loading">
              <p className="text-sm text-muted">Loading virtual keys…</p>
            </div>
          ) : isError ? (
            <div className="flex flex-1 items-center justify-center px-6" data-testid="virtual-keys-load-error">
              <Alert variant="destructive" role="alert">
                Could not load virtual keys: {errorMessage ?? "unknown error"}
              </Alert>
            </div>
          ) : total === 0 ? (
            <VirtualKeysEmpty onCreate={handlers.onCreate} />
          ) : shown.length === 0 ? (
            <div
              className="flex flex-1 flex-col items-center justify-center gap-3 text-center"
              data-testid="virtual-keys-no-match"
            >
              <p className="text-sm text-ink">No keys match</p>
              <button
                type="button"
                className="text-xs text-muted underline underline-offset-4 hover:text-ink"
                onClick={() => setQuery("")}
              >
                Clear search
              </button>
            </div>
          ) : (
            <div className="min-h-0 flex-1 overflow-y-auto">
              <div className="hidden sm:block">
                <VirtualKeysTable
                  keys={shown}
                  servers={servers}
                  vmcps={vmcps}
                  handlers={handlers}
                  pending={pending}
                />
              </div>
              <div className="sm:hidden">
                {shown.map((row) => (
                  <VirtualKeyCard
                    key={row.id}
                    row={row}
                    servers={servers}
                    vmcps={vmcps}
                    handlers={handlers}
                    pending={pending}
                  />
                ))}
              </div>
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
