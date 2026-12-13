import * as React from "react";

import { cn } from "@/lib/utils";

/**
 * Text input shaped like the legacy `inputClass` strings
 * (`w-full rounded-md border border-line px-2 py-1.5 text-sm`) plus
 * the focus treatment login already used, and a 40px minimum touch
 * target (global constraint) via `min-h-10`.
 */
const Input = React.forwardRef<HTMLInputElement, React.ComponentProps<"input">>(
  ({ className, type, ...props }, ref) => (
    <input
      ref={ref}
      type={type}
      data-slot="input"
      className={cn(
        "flex min-h-10 w-full rounded-md border border-line bg-surface px-3 py-1.5 text-sm shadow-none transition-colors placeholder:text-muted focus-visible:border-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-50",
        className,
      )}
      {...props}
    />
  ),
);
Input.displayName = "Input";

export { Input };
