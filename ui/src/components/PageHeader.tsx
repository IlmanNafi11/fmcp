import type { ReactNode } from "react";

export interface PageHeaderProps {
  /** The page's top-bar class string, passed verbatim (each page owns its height and inset). */
  className: string;
  title: ReactNode;
  /** The h1 class string; defaults to the compact pages' type. */
  titleClassName?: string;
  /** Count text beside the title; when omitted the heading renders alone. */
  count?: ReactNode;
  countTestId?: string;
  countAriaLive?: "off" | "polite" | "assertive";
  /** Right slot: the search field and the primary button. */
  children?: ReactNode;
  "data-testid"?: string;
}

const DEFAULT_TITLE_CLASS =
  "text-lg/[24px] font-semibold tracking-[-0.2px] text-ink sm:text-xl/[28px] sm:tracking-[-0.3px]";

/**
 * One top bar for the console pages (audit 2026-12-27 C4/O1): the h1
 * with an optional count on the left and the page's search/action slot
 * on the right, on the page's own root class string. Servers passes its
 * 28px title; the four compact pages share the default.
 */
export function PageHeader({
  className,
  title,
  titleClassName = DEFAULT_TITLE_CLASS,
  count,
  countTestId,
  countAriaLive,
  children,
  ...rest
}: PageHeaderProps) {
  const heading = <h1 className={titleClassName}>{title}</h1>;
  return (
    <header className={className} {...rest}>
      {count !== undefined ? (
        <div className="flex min-w-0 items-baseline gap-2.5">
          {heading}
          <span
            className="text-[13px]/[18px] text-faint"
            data-testid={countTestId}
            aria-live={countAriaLive}
          >
            {count}
          </span>
        </div>
      ) : (
        heading
      )}
      <div className="flex items-center gap-2 sm:gap-3">{children}</div>
    </header>
  );
}
