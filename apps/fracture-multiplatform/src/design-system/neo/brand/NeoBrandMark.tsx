import fractureIcon from "/icons/128x128.png";

import { cn } from "@/shared/ui/utils";

export interface NeoBrandMarkProps {
  className?: string;
  /** Show compact wordmark beside the icon on wide sidebars. */
  showWordmark?: boolean;
  wordmarkClassName?: string;
}

export function NeoBrandMark({
  className,
  showWordmark = false,
  wordmarkClassName = "sr-only truncate font-display text-label-caps uppercase tracking-[0.2em] text-primary-fixed lg:not-sr-only",
}: NeoBrandMarkProps) {
  return (
    <span
      className={cn(
        "inline-flex min-w-0 max-w-full items-center justify-center gap-3",
        showWordmark && "lg:justify-start",
        className,
      )}
    >
      <img src={fractureIcon} alt="" width={32} height={32} className="size-8 shrink-0" />
      <span className={showWordmark ? wordmarkClassName : "sr-only"}>Fracture</span>
    </span>
  );
}
