import type { ReactNode } from "react";

import { NeoButton, NeoPanel } from "@/design-system/neo";
import { cn } from "@/shared/ui/utils";

export interface ContextEmptyAction {
  label: string;
  onClick: () => void;
}

export interface ContextEmptyPanelProps {
  title: string;
  description: string;
  primaryAction?: ContextEmptyAction;
  secondaryAction?: ContextEmptyAction;
  compact?: boolean;
  className?: string;
  children?: ReactNode;
}

export function ContextEmptyPanel({
  title,
  description,
  primaryAction,
  secondaryAction,
  compact = false,
  className,
  children,
}: ContextEmptyPanelProps) {
  return (
    <NeoPanel
      className={cn(
        "w-full overflow-hidden",
        compact ? "p-4" : "p-5 md:p-6",
        className,
      )}
    >
      <div className={cn("space-y-4", compact && "space-y-3")}>
        <div>
          <h3
            className={cn(
              "font-display text-on-surface",
              compact ? "text-headline-sm-mobile" : "text-headline-lg-mobile",
            )}
          >
            {title}
          </h3>
          <p
            className={cn(
              "mt-2 font-body-md text-on-surface-variant",
              compact ? "text-body-sm" : "text-body-md",
            )}
          >
            {description}
          </p>
        </div>

        {children}

        {primaryAction || secondaryAction ? (
          <div className="flex flex-wrap gap-2">
            {primaryAction ? (
              <NeoButton onClick={primaryAction.onClick}>
                {primaryAction.label}
              </NeoButton>
            ) : null}
            {secondaryAction ? (
              <NeoButton variant="secondary" onClick={secondaryAction.onClick}>
                {secondaryAction.label}
              </NeoButton>
            ) : null}
          </div>
        ) : null}
      </div>
    </NeoPanel>
  );
}
