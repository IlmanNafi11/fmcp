import * as React from "react";

import { cn } from "@/lib/utils";

/**
 * Text input on the console surface: 40px tall, 8px radius, the quiet
 * glass fill and hairline, 13px text. Focus draws the spec's 2px ring at
 * 2px offset. `placeholder:text-faint` is the `#7A7E80` the specs use for
 * every placeholder.
 */
const Input = React.forwardRef<HTMLInputElement, React.ComponentProps<"input">>(
  ({ className, type, ...props }, ref) => (
    <input
      ref={ref}
      type={type}
      data-slot="input"
      className={cn(
        "flex min-h-10 w-full rounded-lg border border-line bg-glass px-3 py-1.5 text-[13px] text-ink shadow-none transition-colors placeholder:text-faint hover:border-white/14 focus-visible:border-white/24 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-50",
        className,
      )}
      {...props}
    />
  ),
);
Input.displayName = "Input";

export { Input };
