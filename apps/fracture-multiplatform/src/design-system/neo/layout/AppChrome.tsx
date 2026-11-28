import type { ReactNode } from "react";

import { cn } from "@/shared/ui/utils";

export type AppChromeSurface = "mobile" | "desktop";

export type AppChromeProps = {
  children: ReactNode;
  /** When `mobile`, applies `.mobile-safe-area` padding from the theme layer. */
  surface?: AppChromeSurface;
  className?: string;
};

/**
 * Full-viewport app shell: ambient primary/cyan glow layers, safe-area on mobile,
 * min-height dvh. Grid dot background is inherited from `body` in index.css.
 */
export function AppChrome({ children, surface = "desktop", className }: AppChromeProps) {
  const isMobile = surface === "mobile";

  return (
    <div
      className={cn(
        "relative isolate h-full min-h-dvh w-full overflow-hidden bg-transparent text-on-surface",
        isMobile && "mobile-safe-area",
        className,
      )}
    >
      <div aria-hidden className="pointer-events-none absolute inset-0 overflow-hidden">
        <div className="absolute -left-1/4 top-0 size-112 rounded-full bg-primary-fixed/10 blur-3xl" />
        <div className="absolute -right-1/4 bottom-0 size-96 rounded-full bg-tertiary-fixed/10 blur-3xl" />
        <div className="absolute left-1/2 top-1/3 size-64 -translate-x-1/2 rounded-full bg-primary-container/5 blur-[100px]" />
      </div>

      <div className="relative z-10 flex h-full min-h-0 w-full flex-col overflow-hidden">
        {children}
      </div>
    </div>
  );
}
