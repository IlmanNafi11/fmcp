import * as React from "react";

import { cn } from "@/lib/utils";

/** Label matching the legacy `labelClass` (`block text-sm font-medium`). */
const Label = React.forwardRef<
  HTMLLabelElement,
  React.ComponentProps<"label">
>(({ className, ...props }, ref) => (
  <label
    ref={ref}
    data-slot="label"
    className={cn("block text-sm font-medium", className)}
    {...props}
  />
));
Label.displayName = "Label";

export { Label };
