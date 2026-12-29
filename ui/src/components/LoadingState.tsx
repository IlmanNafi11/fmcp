import { Skeleton } from "@/components/ui/skeleton";
import { cn } from "@/lib/utils";

export type LoadingVariant = "table" | "cards" | "form";

export interface LoadingStateProps {
  variant?: LoadingVariant;
  /** Skeleton rows (table/cards) or fields (form). Defaults to 3. */
  rows?: number;
  className?: string;
  /** Legacy loading testid kept on the root (e.g. `servers-loading`). */
  "data-testid"?: string;
}

/**
 * Shared loading placeholder. Replaces the scattered
 * "Loading …" paragraphs with skeleton shapes that match the
 * eventual layout, so pages don't jump when data lands.
 */
export function LoadingState({
  variant = "table",
  rows = 3,
  className,
  ...rest
}: LoadingStateProps) {
  const items = Array.from({ length: Math.max(1, rows) }, (_, i) => i);
  return (
    <div data-slot="loading-state" className={cn("space-y-3", className)} {...rest}>
      {variant === "table" &&
        items.map((i) => (
          <div key={i} className="flex items-center gap-4">
            <Skeleton className="h-4 w-1/4" />
            <Skeleton className="h-4 w-1/6" />
            <Skeleton className="h-4 w-1/5" />
            <Skeleton className="h-6 w-20 rounded-full" />
          </div>
        ))}
      {variant === "cards" &&
        items.map((i) => (
          <div key={i} className="rounded-xl border border-line p-4">
            <Skeleton className="h-4 w-1/3" />
            <Skeleton className="mt-3 h-3 w-2/3" />
            <Skeleton className="mt-2 h-3 w-1/2" />
          </div>
        ))}
      {variant === "form" &&
        items.map((i) => (
          <div key={i}>
            <Skeleton className="h-3 w-24" />
            <Skeleton className="mt-2 h-10 w-full" />
          </div>
        ))}
    </div>
  );
}
