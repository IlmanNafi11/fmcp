import * as React from "react";
import { Button as AnimateButton } from "@animate-ui/react/primitives/buttons/button";
import { cva, type VariantProps } from "class-variance-authority";

import { cn } from "@/lib/utils";

/**
 * House button on the Animate UI motion button primitive: same
 * hover/tap scale language as the library, palette pinned to the console
 * tokens (`--color-*`) so the copied-in components and the hand-written
 * pages share one look. `data-testid` and all native button props pass
 * through untouched.
 *
 * `default` is the spec's primary recipe: 1px glass hairline over a
 * light gradient with a white label. `outline` is the quiet recipe
 * (`rgba(255,255,255,0.03)` fill) used by Cancel, Tools and copy actions.
 */
const buttonVariants = cva(
  "inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-md text-sm font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-surface disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:size-4 [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        default:
          "console-glass text-ink hover:[background-image:linear-gradient(180deg,rgb(255_255_255/0.16)_0%,rgb(255_255_255/0.07)_100%)]",
        destructive: "bg-destructive text-black hover:bg-destructive/90",
        outline:
          "console-quiet text-label hover:[background-color:rgb(255_255_255/0.06)] hover:text-ink",
        secondary: "bg-glass-strong text-label hover:bg-glass-strong/80",
        ghost: "text-label hover:bg-glass-strong hover:text-ink",
        link: "text-ink underline-offset-4 hover:underline",
      },
      size: {
        default: "h-10 px-4 py-2",
        sm: "h-8 rounded-md px-3 text-xs",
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
