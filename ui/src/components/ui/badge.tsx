import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";

import { cn } from "@/lib/utils";

/**
 * Status pill on the console surface: translucent tinted fill, matching
 * role colour, 1px hairline. `gray` is the muted "no state to report"
 * chip (Disabled, level `info`); the role shades keep the meaning the
 * legacy `bg-emerald-100 text-emerald-800` pills carried.
 */
const badgeVariants = cva(
  "inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-xs font-medium",
  {
    variants: {
      variant: {
        default: "border-transparent bg-ink text-black",
        secondary: "border-line bg-glass-strong text-label",
        destructive: "border-destructive/30 bg-destructive/10 text-destructive",
        outline: "border-line text-ink",
        success: "border-success/30 bg-success/10 text-success",
        warning: "border-warning/30 bg-warning/10 text-warning",
        danger: "border-destructive/30 bg-destructive/10 text-destructive",
        gray: "border-line bg-glass text-faint",
      },
    },
    defaultVariants: {
      variant: "default",
    },
  },
);

function Badge({
  className,
  variant,
  ...props
}: React.ComponentProps<"span"> & VariantProps<typeof badgeVariants>) {
  return (
    <span data-slot="badge" className={cn(badgeVariants({ variant }), className)} {...props} />
  );
}

export { Badge, badgeVariants };
