import * as React from "react";
import { Button as AnimateButton } from "@animate-ui/react/primitives/buttons/button";
import { cva, type VariantProps } from "class-variance-authority";

import { cn } from "@/lib/utils";

/**
 * House button on the Animate UI motion button primitive: same
 * hover/tap scale language as the library, palette pinned to the
 * existing tokens (accent/line/ink) so legacy pages and new pages
 * look identical. `data-testid` and all native button props pass
 * through untouched.
 */
const buttonVariants = cva(
  "inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-md text-sm font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:size-4 [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        default: "bg-accent text-white hover:bg-accent/90",
        destructive: "bg-red-600 text-white hover:bg-red-700",
        outline:
          "border border-line bg-surface hover:bg-black/5 hover:text-ink",
        secondary: "bg-secondary text-secondary-foreground hover:bg-secondary/80",
        ghost: "hover:bg-black/5 hover:text-ink",
        link: "text-accent underline-offset-4 hover:underline",
      },
      size: {
        default: "h-10 px-4 py-2",
        sm: "h-9 rounded-md px-3",
        lg: "h-11 rounded-md px-8",
        icon: "h-10 w-10",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  },
);

/**
 * Motion handler names differ from React's (`onAnimationStart`
 * takes an `AnimationDefinition`, not a DOM event), so those props
 * are excluded from the public surface instead of cast around.
 */
type MotionConflictingProps =
  | "onAnimationStart"
  | "onAnimationComplete"
  | "onDrag"
  | "onDragStart"
  | "onDragEnd"
  | "onMeasureDragConstraints";

export interface ButtonProps
  extends Omit<
      React.ComponentPropsWithoutRef<"button">,
      "type" | MotionConflictingProps
    >,
    VariantProps<typeof buttonVariants> {
  type?: "button" | "submit" | "reset";
}

const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, type = "button", ...props }, ref) => (
    <AnimateButton
      ref={ref}
      type={type}
      data-slot="button"
      className={cn(buttonVariants({ variant, size }), className)}
      {...props}
    />
  ),
);
Button.displayName = "Button";

export { Button, buttonVariants };
