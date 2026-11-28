import { Router } from "lucide-react";

import { cn } from "@/shared/ui/utils";

export interface NeoBrandMarkProps {
  className?: string;
  /** Show compact wordmark beside the icon on wide sidebars. */
  showWordmark?: boolean;
}

/**
 * Monochrome sidebar brand mark (design ref: Material `router` icon + optional FRACTURE label).
 */
export function NeoBrandMark({ className, showWordmark = false }: NeoBrandMarkProps) {
  return (
    <div
      className={cn(
        "flex min-w-0 max-w-full items-center justify-center gap-3",
        showWordmark && "lg:justify-start",
        className,
      )}
      aria-label="Fracture"
    >
      <Router
        aria-hidden
        className="size-8 shrink-0 text-primary-fixed neo-text-glow-primary"
        strokeWidth={1.5}
      />
      {showWordmark ? (
        <span className="hidden truncate font-display text-label-caps uppercase tracking-[0.2em] text-primary-fixed lg:block">
          Fracture
        </span>
      ) : (
        <span className="sr-only">Fracture</span>
      )}
    </div>
  );
}
