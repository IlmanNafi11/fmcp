import * as React from "react";

import { cn } from "@/lib/utils";

/** Field label on the console surface: 13px, 500, `#D4D4D4`. */
const Label = React.forwardRef<
  HTMLLabelElement,
  React.ComponentProps<"label">
>(({ className, ...props }, ref) => (
  <label
    ref={ref}
    data-slot="label"
    className={cn("block text-[13px]/[18px] font-medium text-label", className)}
    {...props}
  />
));
Label.displayName = "Label";

export { Label };
