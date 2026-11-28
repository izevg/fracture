import { cva, type VariantProps } from "class-variance-authority";
import * as React from "react";

import { cn } from "@/shared/ui/utils";

/** Apply to card titles inside `interactive` NeoPanel for group-hover color transition. */
export const NEO_CARD_HOVER_TITLE_CLASS = "neo-card-hover-title";

const neoPanelVariants = cva(
  [
    "relative overflow-hidden rounded-xl",
    "border border-outline-variant/20",
    "transition-[box-shadow,border-color] duration-300 ease-out",
    "neo-hover-glow",
    "focus-within:border-primary-fixed/50 focus-within:neo-connected-glow-reduced",
  ],
  {
    variants: {
      elevated: {
        true: "neo-glass-panel-elevated shadow-lg",
        false: "neo-glass-panel shadow-md",
      },
      active: {
        true: "border-primary-fixed/50 neo-connected-glow-reduced",
        false: "",
      },
      interactive: {
        true: "group neo-card-hover",
        false: "",
      },
      clickable: {
        true: "cursor-pointer",
        false: "",
      },
    },
    defaultVariants: {
      elevated: false,
      active: false,
      interactive: false,
      clickable: false,
    },
  },
);

export interface NeoPanelProps
  extends React.HTMLAttributes<HTMLDivElement>,
    VariantProps<typeof neoPanelVariants> {}

export const NeoPanel = React.forwardRef<HTMLDivElement, NeoPanelProps>(
  (
    { className, elevated, active, interactive, clickable, children, ...props },
    ref,
  ) => {
    return (
      <div
        ref={ref}
        className={cn(
          neoPanelVariants({ elevated, active, interactive, clickable }),
          className,
        )}
        {...props}
      >
        {children}
      </div>
    );
  },
);

NeoPanel.displayName = "NeoPanel";
