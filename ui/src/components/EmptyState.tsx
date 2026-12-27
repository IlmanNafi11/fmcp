import type { ReactNode } from "react";

import { cn } from "@/lib/utils";

export interface EmptyStateProps {
  title: string;
  description?: string;
  /** Glyph for the 64px illustration tile; omitted, the body starts at the title. */
  icon?: ReactNode;
  action?: ReactNode;
  /** Closing line under the action (13px on lists, 11px on Logs). */
  hint?: ReactNode;
  className?: string;
  /** Legacy list testid kept on the root (e.g. `servers-empty`). */
  "data-testid"?: string;
}

/**
 * One empty/no-match body for the console lists (Servers, Virtual MCP,
 * Virtual Keys, Logs): a 64px rounded tile with the page's glyph, a 24px
 * title, a 13px body capped at 300px (360px from `sm`), an optional
 * action and hint, and the spec's 20/8/24/16 spacers between them. The
 * root is the 390px variant: top-aligned from `pt-12`, centred from `sm`.
 *
 * The legacy list testid rides on the root so automation keeps working.
 */
export function EmptyState({
  title,
  description,
  icon,
  action,
  hint,
  className,
  ...rest
}: EmptyStateProps) {
  return (
    <div
      data-slot="empty-state"
      className={cn(
        "flex flex-1 flex-col items-center px-4 pb-11 pt-12 text-center sm:justify-center sm:py-10",
        className,
      )}
      {...rest}
    >
      {icon ? (
        <div
          data-slot="empty-state-tile"
          className="flex size-16 shrink-0 items-center justify-center rounded-2xl border border-line bg-glass"
        >
          {icon}
        </div>
      ) : null}
      <div data-slot="empty-state-spacer" className="h-5 shrink-0" aria-hidden="true" />
      <h2 className="text-base/[24px] font-semibold text-ink">{title}</h2>
      <div data-slot="empty-state-spacer" className="h-2 shrink-0" aria-hidden="true" />
      {description ? (
        <p className="max-w-[300px] text-[13px]/[20px] text-muted sm:max-w-[360px]">
          {description}
        </p>
      ) : null}
      <div data-slot="empty-state-spacer" className="h-6 shrink-0" aria-hidden="true" />
      {action}
      {hint ? <p className="text-[11px]/[16px] text-faint">{hint}</p> : null}
    </div>
  );
}
