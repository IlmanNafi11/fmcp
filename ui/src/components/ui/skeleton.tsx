import { cn } from "@/lib/utils";

/**
 * Pulsing placeholder block. The explicit `aria-hidden` keeps screen
 * readers out of loading noise; callers keep the legacy
 * `data-testid="…-loading"` label on a wrapper so automation still
 * sees the loading state.
 */
function Skeleton({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="skeleton"
      aria-hidden="true"
      className={cn("animate-pulse rounded-md bg-glass-strong", className)}
      {...props}
    />
  );
}

export { Skeleton };
