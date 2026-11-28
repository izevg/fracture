import { cva, type VariantProps } from "class-variance-authority";
import * as React from "react";

import { Badge } from "@/shared/ui/surface/badge";
import { cn } from "@/shared/ui/utils";

import { NeoStatusDot } from "./NeoStatusDot";

const neoBadgeVariants = cva(
  [
    "font-label-caps text-label-caps uppercase tracking-widest",
    "rounded border px-2 py-0.5 shadow-none",
    "transition-colors duration-300 ease-out",
  ],
  {
    variants: {
      variant: {
        default:
          "border-outline-variant/50 bg-surface-container text-on-surface-variant",
        success:
          "border-primary-fixed/30 bg-primary-container/10 text-primary-fixed neo-connected-glow-reduced",
        connected:
          "border-primary-fixed/30 bg-primary-container/10 text-primary-fixed neo-connected-glow-reduced",
        reconnecting:
          "border-secondary-fixed/40 bg-secondary-container/10 text-secondary-fixed",
        telemetry:
          "border-tertiary-fixed/30 bg-tertiary-container/10 text-tertiary-fixed neo-text-glow-tertiary",
        protocol:
          "border-outline-variant/50 bg-surface-container text-on-surface-variant",
        meta: "border-outline-variant/40 bg-surface-container-low text-outline font-normal normal-case tracking-normal",
      },
    },
    defaultVariants: {
      variant: "default",
    },
  },
);

export type NeoBadgeVariant = NonNullable<
  VariantProps<typeof neoBadgeVariants>["variant"]
>;

export interface NeoBadgeProps
  extends React.HTMLAttributes<HTMLDivElement>,
    VariantProps<typeof neoBadgeVariants> {
  /** Shows live status dot on connected/success variants. */
  live?: boolean;
}

export function NeoBadge({
  className,
  variant,
  live = false,
  children,
  ...props
}: NeoBadgeProps) {
  const showLiveDot =
    live && (variant === "connected" || variant === "success");

  return (
    <Badge
      variant="outline"
      className={cn(
        neoBadgeVariants({ variant }),
        showLiveDot && "inline-flex items-center gap-1.5",
        className,
      )}
      {...props}
    >
      {showLiveDot ? <NeoStatusDot live size="sm" /> : null}
      {children}
    </Badge>
  );
}
