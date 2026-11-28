import * as React from "react";

import { cn } from "@/shared/ui/utils";

export interface NeoFabProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  /** When true, positions above mobile bottom nav (default). Hidden on md+. */
  mobileOnly?: boolean;
}

export const NeoFab = React.forwardRef<HTMLButtonElement, NeoFabProps>(
  ({ className, mobileOnly = true, children, type = "button", ...props }, ref) => {
    return (
      <button
        ref={ref}
        type={type}
        className={cn(
          "neo-focus-ring",
          "fixed bottom-[calc(env(safe-area-inset-bottom,0px)+88px)] right-6 z-40",
          "flex items-center justify-center rounded-full p-4",
          "bg-primary-container text-on-primary-container",
          "neo-connected-glow-reduced",
          "neo-fab-press",
          mobileOnly && "md:hidden",
          className,
        )}
        {...props}
      >
        {children}
      </button>
    );
  },
);

NeoFab.displayName = "NeoFab";
