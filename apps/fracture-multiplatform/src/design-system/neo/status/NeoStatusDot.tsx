import { cva, type VariantProps } from "class-variance-authority";
import * as React from "react";

import { cn } from "@/shared/ui/utils";

const neoStatusDotVariants = cva("shrink-0 rounded-full bg-primary-fixed", {
  variants: {
    size: {
      sm: "size-2",
      md: "size-2.5",
      lg: "size-3",
    },
    live: {
      true: "neo-status-pulse shadow-[0_0_6px_rgba(var(--neo-glow-primary-rgb),0.6)]",
      false: "shadow-[0_0_4px_rgba(var(--neo-glow-primary-rgb),0.4)]",
    },
  },
  defaultVariants: {
    size: "sm",
    live: false,
  },
});

export interface NeoStatusDotProps
  extends Omit<React.HTMLAttributes<HTMLSpanElement>, "children">,
    VariantProps<typeof neoStatusDotVariants> {}

export const NeoStatusDot = React.forwardRef<HTMLSpanElement, NeoStatusDotProps>(
  ({ className, size, live, ...props }, ref) => {
    return (
      <span
        ref={ref}
        role="presentation"
        aria-hidden
        className={cn(neoStatusDotVariants({ size, live }), className)}
        {...props}
      />
    );
  },
);

NeoStatusDot.displayName = "NeoStatusDot";
