import type { ReactNode } from "react";

import { cn } from "@/lib/utils";

export interface EmptyStateProps {
  title: string;
  description?: string;
  action?: ReactNode;
  className?: string;
  /** Legacy list testid kept on the root (e.g. `servers-empty`). */
  "data-testid"?: string;
}

/**
 * Shared empty state for lists that loaded successfully but have no
 * rows. Replaces the scattered `…-empty` paragraphs; the legacy
 * testid rides on the root so automation keeps working.
 */
export function EmptyState({ title, description, action, className, ...rest }: EmptyStateProps) {
  return (
    <div
      data-slot="empty-state"
      className={cn(
        "flex flex-col items-center justify-center rounded-xl border border-dashed border-line px-6 py-12 text-center",
        className,
      )}
      {...rest}
    >
      <p className="text-sm font-medium">{title}</p>
      {description ? <p className="mt-1 max-w-sm text-sm text-muted">{description}</p> : null}
      {action ? <div className="mt-4">{action}</div> : null}
    </div>
  );
}
