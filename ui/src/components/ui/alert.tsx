import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";

import { cn } from "@/lib/utils";

/**
 * Inline banner matching the legacy alert strings
 * (`rounded-md bg-red-50 px-3 py-2 text-sm text-red-700`,
 * `bg-emerald-50 … text-emerald-800`, `bg-amber-50 … text-amber-800`).
 * Renders `role="alert"` by default like the hand-rolled banners did.
 */
const alertVariants = cva("relative w-full rounded-md px-3 py-2 text-sm", {
  variants: {
    variant: {
      default: "bg-black/5 text-ink",
      destructive: "bg-red-50 text-red-700",
      success: "bg-emerald-50 text-emerald-800",
      warning: "bg-amber-50 text-amber-800",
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
