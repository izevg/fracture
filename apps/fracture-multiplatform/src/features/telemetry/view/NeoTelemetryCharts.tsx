import * as React from "react";

import {
  formatBitrateValue,
  formatPingValue,
  metricFreshnessTitle,
} from "@/shared/format/metric";
import { cn } from "@/shared/ui/utils";
import type { MetricFreshness, MetricsHistoryPoint } from "@/types";

export interface NeoTelemetryChartsProps
  extends React.HTMLAttributes<HTMLDivElement> {
  history: MetricsHistoryPoint[];
  freshness?: MetricFreshness;
}

export interface TimedMetricPoint {
  at: number;
  value: number | null;
}

const HISTORY_MIN_POINTS = 2;

export function buildGappedSparklinePath(
  points: TimedMetricPoint[],
  width: number,
  height: number,
): string[] {
  const timed = points.filter((point) => Number.isFinite(point.at));
  if (timed.length < HISTORY_MIN_POINTS) {
    return [];
  }

  const tMin = timed[0].at;
  const tMax = timed[timed.length - 1].at;
  const tRange = Math.max(tMax - tMin, 1);
  const numeric = timed
    .map((point) => point.value)
    .filter((value): value is number => value != null && Number.isFinite(value));
  if (numeric.length === 0) {
    return [];
  }

  const min = Math.min(...numeric);
  const max = Math.max(...numeric);
  const range = max - min;
  const segments: string[] = [];
  let current: string[] = [];

  for (const point of timed) {
    if (point.value == null || !Number.isFinite(point.value)) {
      if (current.length >= HISTORY_MIN_POINTS) {
        segments.push(current.join(" "));
      }
      current = [];
      continue;
    }
    const x = ((point.at - tMin) / tRange) * width;
    const y =
      height - (range === 0 ? 0.5 : (point.value - min) / range) * height;
    current.push(
      `${current.length === 0 ? "M" : "L"}${x.toFixed(2)},${y.toFixed(2)}`,
    );
  }
  if (current.length >= HISTORY_MIN_POINTS) {
    segments.push(current.join(" "));
  }
  return segments;
}

function toTimed(
  history: MetricsHistoryPoint[],
  pick: (point: MetricsHistoryPoint) => number | null | undefined,
): TimedMetricPoint[] {
  return history.map((point) => ({
    at: point.sampled_at,
    value: pick(point) ?? null,
  }));
}

interface SparklineProps {
  label: string;
  points: TimedMetricPoint[];
  strokeClassName: string;
  formatLatest: (value: number | null) => string;
  unit?: string;
}

function latestNumeric(points: TimedMetricPoint[]): number | null {
  for (let index = points.length - 1; index >= 0; index -= 1) {
    const value = points[index]?.value;
    if (value != null && Number.isFinite(value)) {
      return value;
    }
  }
  return null;
}

function Sparkline({
  label,
  points,
  strokeClassName,
  formatLatest,
  unit,
}: SparklineProps) {
  const paths = buildGappedSparklinePath(points, 100, 40);
  const latest = latestNumeric(points);

  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center justify-between gap-2">
        <span className="font-label-caps text-[10px] uppercase tracking-widest text-on-surface-variant">
          {label}
        </span>
        <span className="font-code-sm text-[10px] tabular-nums text-on-surface-variant">
          {formatLatest(latest)}
          {latest != null && unit ? ` ${unit}` : ""}
        </span>
      </div>
      <div className="relative h-10 w-full border-b border-l border-outline-variant/30">
        <div className="pointer-events-none absolute inset-0 flex flex-col justify-between opacity-10">
          <div className="border-t border-outline" />
          <div className="border-t border-outline" />
          <div className="border-t border-outline" />
        </div>
        {paths.length > 0 ? (
          <svg
            className="absolute inset-0 h-full w-full"
            viewBox="0 0 100 40"
            preserveAspectRatio="none"
            aria-hidden
            data-testid={`sparkline-${label.toLowerCase()}`}
          >
            {paths.map((d) => (
              <path
                key={d}
                d={d}
                fill="none"
                strokeWidth="1.5"
                vectorEffect="non-scaling-stroke"
                className={strokeClassName}
              />
            ))}
          </svg>
        ) : (
          <div className="absolute inset-0 flex items-center justify-center font-code-sm text-[10px] text-outline">
            —
          </div>
        )}
      </div>
    </div>
  );
}

export const NeoTelemetryCharts = React.forwardRef<
  HTMLDivElement,
  NeoTelemetryChartsProps
>(({ className, history, freshness = "live", ...props }, ref) => {
  const pingPoints = toTimed(history, (point) => point.ping_ms);
  const rxPoints = toTimed(history, (point) => point.rx_bps);
  const txPoints = toTimed(history, (point) => point.tx_bps);
  const rxPaths = buildGappedSparklinePath(rxPoints, 100, 48);
  const txPaths = buildGappedSparklinePath(txPoints, 100, 48);
  const freshnessLabel = metricFreshnessTitle(freshness);
  const hasBandwidth = rxPaths.length > 0 || txPaths.length > 0;

  return (
    <div
      ref={ref}
      className={cn("flex flex-col gap-3", className)}
      title={freshnessLabel}
      aria-label={`Диагностика телеметрии. ${freshnessLabel}`}
      {...props}
    >
      <Sparkline
        label="PING"
        points={pingPoints}
        strokeClassName="stroke-primary-fixed"
        formatLatest={formatPingValue}
        unit="мс"
      />
      <div className="grid grid-cols-2 gap-3">
        <Sparkline
          label="RX"
          points={rxPoints}
          strokeClassName="stroke-tertiary-fixed"
          formatLatest={formatBitrateValue}
          unit="Mbps"
        />
        <Sparkline
          label="TX"
          points={txPoints}
          strokeClassName="stroke-secondary-fixed"
          formatLatest={formatBitrateValue}
          unit="Mbps"
        />
      </div>
      {hasBandwidth ? (
        <div className="relative h-16 w-full border-b border-l border-outline-variant/30">
          <div className="pointer-events-none absolute inset-0 flex flex-col justify-between opacity-10">
            <div className="border-t border-outline" />
            <div className="border-t border-outline" />
            <div className="border-t border-outline" />
          </div>
          <svg
            className="absolute inset-0 h-full w-full"
            viewBox="0 0 100 48"
            preserveAspectRatio="none"
            aria-hidden
            data-testid="sparkline-combined"
          >
            {rxPaths.map((d) => (
              <path
                key={`rx-${d}`}
                d={d}
                fill="none"
                strokeWidth="1.5"
                vectorEffect="non-scaling-stroke"
                className="stroke-tertiary-fixed"
              />
            ))}
            {txPaths.map((d) => (
              <path
                key={`tx-${d}`}
                d={d}
                fill="none"
                strokeWidth="1.5"
                vectorEffect="non-scaling-stroke"
                className="stroke-secondary-fixed opacity-80"
              />
            ))}
          </svg>
          <div className="absolute bottom-1 right-1 flex gap-3 font-label-caps text-[8px] uppercase tracking-widest text-on-surface-variant">
            <span className="flex items-center gap-1">
              <span className="size-1.5 rounded-full bg-tertiary-fixed" />
              RX
            </span>
            <span className="flex items-center gap-1">
              <span className="size-1.5 rounded-full bg-secondary-fixed" />
              TX
            </span>
          </div>
        </div>
      ) : null}
    </div>
  );
});

NeoTelemetryCharts.displayName = "NeoTelemetryCharts";
