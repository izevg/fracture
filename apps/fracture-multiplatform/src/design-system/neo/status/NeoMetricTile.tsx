import { cva, type VariantProps } from "class-variance-authority";
import * as React from "react";

import { metricFreshnessTitle } from "@/shared/format/metric";
import { cn } from "@/shared/ui/utils";
import type { MetricFreshness } from "@/types";

const neoMetricTileVariants = cva(
  [
    "group neo-card-hover neo-glass-panel rounded p-3",
    "relative flex flex-col items-center justify-center",
    "transition-[box-shadow,border-color,opacity] duration-300 ease-out",
  ],
  {
    variants: {
      variant: {
        primary: "",
        cyan: "",
        secondary: "",
      },
      freshness: {
        live: "",
        measuring: "neo-animate-pulse-glow opacity-80",
        stale: "opacity-60",
        no_data: "opacity-50",
      },
    },
    defaultVariants: {
      variant: "primary",
      freshness: "live",
    },
  },
);

const labelVariants = cva("font-label-caps text-label-caps uppercase mb-1", {
  variants: {
    variant: {
      primary: "text-on-surface-variant",
      cyan: "text-tertiary-fixed",
      secondary: "text-secondary-fixed",
    },
    freshness: {
      live: "",
      measuring: "",
      stale: "",
      no_data: "text-outline",
    },
  },
  defaultVariants: {
    variant: "primary",
    freshness: "live",
  },
});

const valueVariants = cva("font-code-sm text-code-sm tabular-nums", {
  variants: {
    variant: {
      primary: "text-primary-fixed",
      cyan: "text-tertiary-fixed",
      secondary: "text-secondary-fixed",
    },
    freshness: {
      live: "",
      measuring: "",
      stale: "",
      no_data: "text-on-surface-variant",
    },
  },
  defaultVariants: {
    variant: "primary",
    freshness: "live",
  },
});

export type NeoMetricTileVariant = NonNullable<
  VariantProps<typeof neoMetricTileVariants>["variant"]
>;

export interface NeoMetricTileProps
  extends Omit<React.HTMLAttributes<HTMLDivElement>, "children">,
    VariantProps<typeof neoMetricTileVariants> {
  label: string;
  value: React.ReactNode;
  unit?: string;
  freshness?: MetricFreshness;
}

export const NeoMetricTile = React.forwardRef<HTMLDivElement, NeoMetricTileProps>(
  (
    {
      className,
      variant,
      freshness = "live",
      label,
      value,
      unit,
      title,
      ...props
    },
    ref,
  ) => {
    const freshnessLabel = metricFreshnessTitle(freshness);
    const resolvedTitle = title ?? freshnessLabel;
    const showUnit = Boolean(unit) && value !== "—";
    const ariaLabel = `${label}: ${value}${showUnit ? ` ${unit}` : ""}. ${freshnessLabel}`;

    return (
      <div
        ref={ref}
        className={cn(neoMetricTileVariants({ variant, freshness }), className)}
        title={resolvedTitle}
        aria-label={ariaLabel}
        {...props}
      >
        {freshness === "stale" ? (
          <span
            className="absolute right-2 top-2 size-1.5 rounded-full bg-outline"
            aria-hidden
          />
        ) : null}
        <span className={cn(labelVariants({ variant, freshness }))}>{label}</span>
        <div className="flex items-baseline gap-1">
          <span className={cn(valueVariants({ variant, freshness }))}>{value}</span>
          {showUnit ? (
            <span className="font-label-caps text-[8px] uppercase tracking-widest text-outline">
              {unit}
            </span>
          ) : null}
        </div>
      </div>
    );
  },
);

NeoMetricTile.displayName = "NeoMetricTile";
