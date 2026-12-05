import type { ReactNode } from "react";

import { cn } from "@/shared/ui/utils";

export type AppChromeSurface = "mobile" | "desktop";

export type AppChromeProps = {
  children: ReactNode;
  /** When `mobile`, applies `.mobile-safe-area` padding from the theme layer. */
  surface?: AppChromeSurface;
  className?: string;
};

/** Full-viewport shell with mobile safe areas and TV overscan. */
export function AppChrome({ children, surface = "desktop", className }: AppChromeProps) {
  const isMobile = surface === "mobile";

  return (
    <div
      className={cn(
        "neo-app-chrome relative isolate h-full min-h-dvh w-full overflow-hidden bg-transparent text-on-surface",
        isMobile && "mobile-safe-area",
        className,
      )}
    >
      <div className="flex h-full min-h-0 w-full flex-col overflow-hidden">
        {children}
      </div>
    </div>
  );
}
