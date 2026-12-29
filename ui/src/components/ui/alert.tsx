import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";

import { cn } from "@/lib/utils";

/**
 * Inline banner on the console surface. Each variant is a tinted
 * translucent fill plus the matching role colour, so a banner reads as a
 * layer over the page instead of a solid block: destructive `#F87171`,
 * success `#4ADE80`, warning `#FBBF24`, default the plain glass fill.
 * Renders `role="alert"` by default like the hand-rolled banners did.
 */
const alertVariants = cva("relative w-full rounded-md border px-3 py-2 text-sm", {
  variants: {
    variant: {
      default: "border-line bg-glass text-ink",
      destructive: "border-destructive/30 bg-destructive/10 text-destructive",
      success: "border-success/30 bg-success/10 text-success",
      warning: "border-warning/30 bg-warning/10 text-warning",
    },
  },
  defaultVariants: {
    variant: "default",
  },
});

const Alert = React.forwardRef<
  HTMLDivElement,
  React.ComponentProps<"div"> & VariantProps<typeof alertVariants>
>(({ className, variant, role = "alert", ...props }, ref) => (
  <div
    ref={ref}
    role={role}
    data-slot="alert"
    className={cn(alertVariants({ variant }), className)}
    {...props}
  />
));
Alert.displayName = "Alert";

export { Alert, alertVariants };
