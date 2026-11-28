import * as React from "react";

import { cn } from "@/shared/ui/utils";

export type NeoProgressBarVariant = "default" | "error" | "done";

export interface NeoProgressBarProps extends React.HTMLAttributes<HTMLDivElement> {
  /** Fill percent 0–100. Sets `--neo-progress` on the fill element. */
  value: number;
  variant?: NeoProgressBarVariant;
}

export function NeoProgressBar({
  value,
  variant = "default",
  className,
  ...props
}: NeoProgressBarProps) {
  const clamped = Math.min(100, Math.max(0, value));

  return (
    <div
      className={cn(
        "h-2 overflow-hidden rounded-full bg-surface-container-highest",
        className,
      )}
      role="progressbar"
      aria-valuenow={clamped}
      aria-valuemin={0}
      aria-valuemax={100}
      {...props}
    >
      <div
        className={cn(
          "h-2 rounded-full transition-[width] duration-300 ease-out [width:var(--neo-progress)]",
          variant === "error" && "bg-error",
          variant === "done" && "bg-primary-fixed shadow-[0_0_8px_var(--neo-glow-primary-soft)]",
          variant === "default" && "neo-wizard-progress-fill",
        )}
        style={
          {
            "--neo-progress": `${clamped}%`,
          } as React.CSSProperties
        }
      />
    </div>
  );
}
