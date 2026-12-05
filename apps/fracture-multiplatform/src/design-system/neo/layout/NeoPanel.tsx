import { cva, type VariantProps } from "class-variance-authority";
import * as React from "react";

import { cn } from "@/shared/ui/utils";

/** Apply to card titles inside an interactive NeoPanel for hover and focus color. */
export const NEO_CARD_HOVER_TITLE_CLASS = "neo-card-hover-title";

const neoPanelVariants = cva(
  "relative overflow-hidden rounded-xl border border-outline-variant/40",
  {
    variants: {
      elevated: {
        true: "bg-surface-container-high/85",
        false: "bg-surface-container/85",
      },
      active: {
        true: "border-primary-fixed/50",
        false: "",
      },
      interactive: {
        true: "neo-panel-interactive group transition-colors duration-hover ease-emil hover:bg-surface-container-high focus-within:border-primary-fixed/50",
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
    VariantProps<typeof neoPanelVariants> {
  stripe?: boolean;
}

export const NeoPanel = React.forwardRef<HTMLDivElement, NeoPanelProps>(
  (
    { className, elevated, active, interactive, clickable, stripe, children, ...props },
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
        {stripe && (
          <span aria-hidden="true" className="pointer-events-none absolute inset-y-3 left-0 w-1 rounded-r bg-primary-fixed" />
        )}
        {children}
      </div>
    );
  },
);

NeoPanel.displayName = "NeoPanel";
