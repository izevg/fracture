import type { ReactNode } from "react";

import { cn } from "@/shared/ui/utils";

export interface DpadHintBarProps {
  hints?: ReactNode;
  className?: string;
}

export function DpadHintBar({ hints = "◀▶ Выбор · OK Подтвердить · ↩ Назад", className }: DpadHintBarProps) {
  return (
    <footer className={cn("flex shrink-0 flex-wrap items-center justify-between gap-4 border-t border-outline-variant/35 pt-3 font-code text-base", className)}>
      <p className="tracking-wide text-on-surface-variant">{hints}</p>
      <span className="text-tertiary-fixed">D-Pad Ready</span>
    </footer>
  );
}
