import type { KeyViewResponse, KeyViewTarget } from "../../../api/virtual";
import { Button } from "@/components/ui/button";
import { DialogShell } from "@/components/ui/dialog";
import { cn } from "@/lib/utils";

/**
 * Read-only View grants dialog (`design-project/docs/design/specs/
 * virtual-keys.md` → Blocks, `contracts.md` §19): one block per target
 * kind (MCP servers, Virtual MCPs), each granted target with its `all`
 * or include/exclude tool reach and its `enabled`/missing state, and a
 * footer Close + Edit. Never writes and never shows a token.
 */

function reachText(target: KeyViewTarget): string {
  if (target.tools.all) return "All tools";
  const parts: string[] = [];
  if (target.tools.include.length > 0) {
    parts.push(`include ${target.tools.include.join(", ")}`);
  }
  if (target.tools.exclude.length > 0) {
    parts.push(`exclude ${target.tools.exclude.join(", ")}`);
  }
  return parts.join(" · ");
}

function targetTitle(target: KeyViewTarget): string {
  if (target.name !== null) return target.name;
  return target.slug !== null ? target.slug : "Removed target";
}

function targetAccountId(target: KeyViewTarget): string | null {
  return typeof target.account_id === "string" && target.account_id.length > 0
    ? target.account_id
    : null;
}

function targetKey(target: KeyViewTarget): string {
  const accountId = targetAccountId(target);
  return accountId !== null ? `${target.id}:${accountId}` : target.id;
}

function targetSlug(target: KeyViewTarget): string {
  const accountId = targetAccountId(target);
  return accountId !== null ? `${target.id}-${accountId}` : target.id;
}

function TargetRow({ target, kind }: { target: KeyViewTarget; kind: "server" | "vmcp" }) {
  const missing = target.name === null && target.slug === null;
  const slug = targetSlug(target);
  const meta =
    target.slug !== null
      ? kind === "server"
        ? target.slug
        : `/mcp/${target.slug}`
      : "No longer exists";
  const state = missing ? "removed" : target.enabled ? null : "disabled";
  return (
    <li
      data-testid={`key-view-target-${kind}-${slug}`}
      className={cn(
        "flex items-start gap-2.5 rounded-[9px] border border-white/[0.08] bg-white/[0.02] px-2.5 py-2",
        state !== null && "opacity-80",
      )}
    >
      <div className="min-w-0 flex-1">
        <p
          className={cn(
            "truncate text-[13px]/[18px] font-medium",
            missing ? "text-faint italic" : "text-ink",
          )}
          title={targetTitle(target)}
          data-testid={`key-view-name-${kind}-${slug}`}
        >
          {targetTitle(target)}
        </p>
        {targetAccountId(target) !== null && target.account_name != null ? (
          <p
            className="truncate text-[11px]/[16px] text-label"
            data-testid={`key-view-account-${kind}-${slug}`}
          >
            {target.account_name}
            {target.account_handle != null ? (
              <span className="font-mono text-faint"> · {target.account_handle}</span>
            ) : null}
          </p>
        ) : null}
        <p
          className="truncate text-[11px]/[16px] text-faint"
          data-testid={`key-view-meta-${kind}-${slug}`}
        >
          {meta}
          {state === "disabled" ? " · disabled" : ""}
          {state === "removed" ? " · removed" : ""}
        </p>
      </div>
      <span
        className="shrink-0 text-right text-[11px]/[16px] text-muted"
        data-testid={`key-view-reach-${kind}-${slug}`}
      >
        {reachText(target)}
      </span>
    </li>
  );
}

function TargetBlock({
  kind,
  title,
  targets,
}: {
  kind: "server" | "vmcp";
  title: string;
  targets: KeyViewTarget[];
}) {
  return (
    <div
      role="group"
      aria-label={title}
      data-testid={`key-view-block-${kind}`}
      className="flex flex-col gap-1.5 rounded-[10px] border border-white/[0.06] bg-white/[0.015] p-2.5"
    >
      <div className="flex items-center gap-2 px-1">
        <span className="text-xs/[16px] font-semibold text-ink">{title}</span>
        <span className="text-[11px]/[16px] text-faint" data-testid={`key-view-${kind}-count`}>
          {targets.length} {targets.length === 1 ? "target" : "targets"}
        </span>
      </div>
      {targets.length === 0 ? (
        <p className="px-1 py-1 text-[11px]/[16px] text-faint">None granted.</p>
      ) : (
        <ul className="flex flex-col gap-1.5" role="list">
          {targets.map((target) => (
            <TargetRow key={targetKey(target)} target={target} kind={kind} />
          ))}
        </ul>
      )}
    </div>
  );
}

export function KeyGrantsViewDialog({
  view,
  onEdit,
  onClose,
}: {
  view: KeyViewResponse;
  onEdit: () => void;
  onClose: () => void;
}) {
  return (
    <DialogShell
      title={view.key.name.length > 0 ? view.key.name : "Virtual key"}
      subtitle={
        <p className="-mt-0.5 text-[13px]/[18px] text-muted" data-testid="key-view-subtitle">
          Read-only view · what this key may reach
        </p>
      }
      testId="key-view-modal"
      onClose={onClose}
      closeFirst
      titleClassName="leading-[24px] tracking-[-0.2px]"
      panelClassName="flex max-h-[calc(100dvh-32px)] w-full max-w-[620px] flex-col gap-0 overflow-hidden rounded-2xl border-white/10 bg-elevated p-0"
      headerClassName="shrink-0 px-6 pt-[22px] pb-4"
    >
      <div data-testid="key-view-dialog" className="flex min-h-0 flex-1 flex-col">
        <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto px-6 pb-5 pt-0.5">
          <TargetBlock kind="server" title="MCP servers" targets={view.servers} />
          <TargetBlock kind="vmcp" title="Virtual MCPs" targets={view.vmcps} />
        </div>
        <div className="flex shrink-0 items-center justify-end gap-2 border-t border-white/[0.08] px-6 py-3.5">
          <Button
            type="button"
            variant="ghost"
            data-testid="key-view-close"
            onClick={onClose}
            className="text-[12px]/[16px] font-medium"
          >
            Close
          </Button>
          <Button
            type="button"
            data-testid="key-view-edit"
            onClick={onEdit}
            className="text-[12px]/[16px] font-semibold"
          >
            Edit
          </Button>
        </div>
      </div>
    </DialogShell>
  );
}
