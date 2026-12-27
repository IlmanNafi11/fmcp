import type { ReactNode } from "react";

import { cn } from "@/lib/utils";

export interface EmptyStateProps {
  title: string;
  description?: string;
  /** Glyph for the 64px illustration tile; omitted, the body starts at the title. */
  icon?: ReactNode;
  action?: ReactNode;
  /** Closing line under the action: an icon + text pair on lists, plain text on Logs. */
  hint?: ReactNode;
  /**
   * `spacers` (default) is the Virtual Keys / Logs body: 390px top-aligned
   * (pt-12, centred from `sm`) with explicit 20/8/24/16 spacer divs.
   * `margins` is the Servers / Virtual MCP body: centred at every width
   * (justify-center, py-12, sm:py-16) with `mt-*` margins between blocks.
   * The two are different design specs, kept apart on purpose.
   */
  layout?: "spacers" | "margins";
  /** Extra classes for the 64px tile (e.g. `gap-1.5 text-faint`). */
  tileClassName?: string;
  /** Extra classes for the 13px body (e.g. `sm:w-[340px]`). */
  bodyClassName?: string;
  /** Replaces the hint's type size (e.g. Logs' `text-[11px]/[16px]`). */
  hintClassName?: string;
  className?: string;
  /** Legacy list testid kept on the root (e.g. `servers-empty`). */
  "data-testid"?: string;
}

/**
 * One empty/no-match body for the console lists (Servers, Virtual MCP,
 * Virtual Keys, Logs): a 64px rounded tile with the page's glyph, a 24px
 * title, a 13px body capped at 300px (360px from `sm`), an optional
 * action and hint. See `layout` for the two spacing systems the design
 * specs give the pages.
 *
 * The legacy list testid rides on the root so automation keeps working.
 */
export function EmptyState({
  title,
  description,
  icon,
  action,
  hint,
  layout = "spacers",
  tileClassName,
  bodyClassName,
  hintClassName,
  className,
  ...rest
}: EmptyStateProps) {
  const margins = layout === "margins";
  const hintBase = cn(
    "flex items-center gap-1.5 text-xs/[16px] text-faint",
    margins && "mt-4",
  );
  return (
    <div
      data-slot="empty-state"
      className={cn(
        "flex flex-1 flex-col items-center px-4 text-center",
        margins
          ? "justify-center py-12 sm:py-16"
          : "pb-11 pt-12 sm:justify-center sm:py-10",
        className,
      )}
      {...rest}
    >
      {icon ? (
        <div
          data-slot="empty-state-tile"
          className={cn(
            "flex size-16 items-center justify-center rounded-2xl border border-line bg-glass",
            margins ? "gap-1.5 text-faint" : "shrink-0",
            tileClassName,
          )}
        >
          {icon}
        </div>
      ) : null}
      {margins ? null : (
        <div data-slot="empty-state-spacer" className="h-5 shrink-0" aria-hidden="true" />
      )}
      <h2
        className={cn(
          "text-base/[24px] font-semibold text-ink",
          margins && "mt-5",
        )}
      >
        {title}
      </h2>
      {margins ? null : (
        <div data-slot="empty-state-spacer" className="h-2 shrink-0" aria-hidden="true" />
      )}
      {description ? (
        <p
          className={cn(
            margins
              ? "w-[300px] max-w-full text-[13px]/[20px] text-muted"
              : "max-w-[300px] text-[13px]/[20px] text-muted sm:max-w-[360px]",
            margins && "mt-2",
            bodyClassName,
          )}
        >
          {description}
        </p>
      ) : null}
      {margins ? null : (
        <div data-slot="empty-state-spacer" className="h-6 shrink-0" aria-hidden="true" />
      )}
      {action}
      {hint ? (
        <>
          {margins ? null : action ? (
            <div data-slot="empty-state-spacer" className="h-4 shrink-0" aria-hidden="true" />
          ) : null}
          <p className={cn(hintBase, hintClassName)}>{hint}</p>
        </>
      ) : null}
    </div>
  );
}
