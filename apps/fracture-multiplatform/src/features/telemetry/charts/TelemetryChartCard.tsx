import * as React from "react";

import {
  buildSeriesGeometry,
  DEFAULT_PLOT_PADDING,
  findNearestIndex,
  formatAxisTick,
  type TimedMetricPoint,
} from "./scale";
import { cn } from "@/shared/ui/utils";
import type { MetricFreshness } from "@/types";

export interface TelemetryChartSeries {
  id: string;
  label: string;
  points: TimedMetricPoint[];
  strokeClassName: string;
  fillClassName: string;
  dotClassName: string;
  formatValue: (value: number | null) => string;
}

export interface TelemetryChartCardProps {
  title: string;
  unit: string;
  series: TelemetryChartSeries[];
  yMax: number;
  ticks: number[];
  /** Optional horizontal dashed reference line (e.g. session average ping). */
  referenceValue?: number | null;
  referenceLabel?: string;
  /** Optional summary text shown in the header (e.g. `мин 24 · ср 36 · макс 54 мс`). */
  summaryText?: string;
  freshness: MetricFreshness;
  height?: number;
  testId?: string;
  ariaSummary: string;
}

const VIEW_WIDTH = 320;
const VIEW_HEIGHT = 96;

function formatTimeShort(epochMs: number): string {
  if (!Number.isFinite(epochMs) || epochMs <= 0) {
    return "";
  }
  const date = new Date(epochMs);
  return date.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

export function TelemetryChartCard({
  title,
  unit,
  series,
  yMax,
  ticks,
  referenceValue,
  referenceLabel,
  summaryText,
  freshness,
  height = 96,
  testId,
  ariaSummary,
}: TelemetryChartCardProps) {
  const [inspectIndex, setInspectIndex] = React.useState<number | null>(null);
  const plotRef = React.useRef<HTMLDivElement>(null);

  const timestamps = React.useMemo(
    () => (series[0]?.points ?? []).map((p) => p.at),
    [series],
  );

  const geometries = React.useMemo(
    () =>
      series.map((s) =>
        buildSeriesGeometry(
          s.points,
          VIEW_WIDTH,
          VIEW_HEIGHT,
          yMax,
          DEFAULT_PLOT_PADDING,
        ),
      ),
    [series, yMax],
  );

  const hasAnyPoints = geometries.some((g) => g.points.length > 0);
  const clampedInspect =
    inspectIndex != null && inspectIndex < timestamps.length
      ? inspectIndex
      : null;

  const referenceY = React.useMemo(() => {
    if (
      referenceValue == null ||
      !Number.isFinite(referenceValue) ||
      referenceValue < 0 ||
      yMax <= 0
    ) {
      return null;
    }
    const innerH =
      VIEW_HEIGHT - DEFAULT_PLOT_PADDING.top - DEFAULT_PLOT_PADDING.bottom;
    const norm = Math.min(Math.max(referenceValue / yMax, 0), 1);
    return DEFAULT_PLOT_PADDING.top + innerH - norm * innerH;
  }, [referenceValue, yMax]);

  const handlePointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!hasAnyPoints || !plotRef.current) return;
    const rect = plotRef.current.getBoundingClientRect();
    if (rect.width <= 0) return;
    const normX = (event.clientX - rect.left) / rect.width;
    setInspectIndex(findNearestIndex(timestamps, normX));
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (!hasAnyPoints || timestamps.length === 0) return;
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      setInspectIndex((prev) =>
        prev == null ? timestamps.length - 1 : Math.max(0, prev - 1),
      );
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      setInspectIndex((prev) =>
        prev == null ? 0 : Math.min(timestamps.length - 1, prev + 1),
      );
    } else if (event.key === "Escape") {
      setInspectIndex(null);
    }
  };

  const activeXPercent = React.useMemo(() => {
    if (clampedInspect == null) return null;
    for (const g of geometries) {
      const match = g.points.find((pt) => pt.index === clampedInspect);
      if (match) {
        return (match.x / VIEW_WIDTH) * 100;
      }
    }
    return null;
  }, [clampedInspect, geometries]);

  const inspectedTimestamp =
    clampedInspect != null ? timestamps[clampedInspect] : null;

  const isDimmed = freshness === "stale" || freshness === "no_data";

  return (
    <figure
      className={cn(
        "flex flex-col gap-1.5 rounded border border-outline-variant/25 bg-surface-container-low/50 p-3 transition-opacity duration-200",
        isDimmed && "opacity-60",
      )}
      aria-label={ariaSummary}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="font-label-caps text-[10px] uppercase tracking-widest text-on-surface-variant">
            {title}
          </span>
          <span className="font-label-caps text-[9px] uppercase tracking-wider text-outline">
            {unit}
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-3 font-code-sm text-[11px] tabular-nums">
          {clampedInspect != null ? (
            <>
              {inspectedTimestamp ? (
                <span className="text-[10px] text-outline">
                  {formatTimeShort(inspectedTimestamp)}
                </span>
              ) : null}
              {series.map((s) => {
                const rawVal = s.points[clampedInspect]?.value ?? null;
                return (
                  <span key={s.id} className="flex items-center gap-1 text-on-surface">
                    <span className={cn("size-1.5 rounded-full", s.dotClassName)} />
                    <span className="text-[10px] text-on-surface-variant">{s.label}</span>
                    <span>{s.formatValue(rawVal)}</span>
                  </span>
                );
              })}
            </>
          ) : (
            <>
              {summaryText ? (
                <span className="text-[10px] text-on-surface-variant">
                  {summaryText}
                </span>
              ) : null}
              {series.map((s) => {
                let latest: number | null = null;
                for (let i = s.points.length - 1; i >= 0; i -= 1) {
                  const v = s.points[i]?.value;
                  if (v != null && Number.isFinite(v)) {
                    latest = v;
                    break;
                  }
                }
                return (
                  <span key={s.id} className="flex items-center gap-1 text-on-surface">
                    <span className={cn("size-1.5 rounded-full", s.dotClassName)} />
                    {series.length > 1 ? (
                      <span className="text-[10px] text-on-surface-variant">{s.label}</span>
                    ) : null}
                    <span>{s.formatValue(latest)}</span>
                  </span>
                );
              })}
            </>
          )}
        </div>
      </div>

      <div className="grid grid-cols-[auto_1fr] items-stretch gap-2">
        {/* Explicit Y-axis ticks (max, mid, 0) */}
        <div
          className="flex flex-col justify-between py-0.5 text-right font-code-sm text-[9px] tabular-nums text-outline"
          aria-hidden
        >
          {ticks.map((tick, idx) => (
            <span key={`${tick}-${idx}`}>{formatAxisTick(tick)}</span>
          ))}
        </div>

        <div
          ref={plotRef}
          tabIndex={hasAnyPoints ? 0 : -1}
          role="img"
          aria-label={ariaSummary}
          onPointerMove={handlePointerMove}
          onPointerLeave={() => setInspectIndex(null)}
          onBlur={() => setInspectIndex(null)}
          onKeyDown={handleKeyDown}
          style={{ height }}
          className="relative w-full select-none rounded-sm border-b border-l border-outline-variant/40 focus-visible:outline focus-visible:outline-2 focus-visible:outline-primary-fixed"
        >
          {/* Horizontal gridlines matching Y-axis ticks */}
          <div className="pointer-events-none absolute inset-0 flex flex-col justify-between opacity-15">
            {ticks.map((tick, idx) => (
              <div key={`grid-${tick}-${idx}`} className="border-t border-outline" />
            ))}
          </div>

          {hasAnyPoints ? (
            <svg
              className="absolute inset-0 h-full w-full overflow-visible"
              viewBox={`0 0 ${VIEW_WIDTH} ${VIEW_HEIGHT}`}
              preserveAspectRatio="none"
              aria-hidden
              data-testid={testId}
            >
              {referenceY != null ? (
                <line
                  x1={DEFAULT_PLOT_PADDING.left}
                  x2={VIEW_WIDTH - DEFAULT_PLOT_PADDING.right}
                  y1={referenceY}
                  y2={referenceY}
                  strokeWidth="1"
                  strokeDasharray="3 3"
                  vectorEffect="non-scaling-stroke"
                  className="stroke-outline/60"
                />
              ) : null}

              {series.map((s, sIdx) => {
                const geom = geometries[sIdx];
                return (
                  <g key={s.id}>
                    {geom.areaPaths.map((d, idx) => (
                      <path
                        key={`area-${s.id}-${idx}`}
                        d={d}
                        className={s.fillClassName}
                      />
                    ))}
                    {geom.linePaths.map((d, idx) => (
                      <path
                        key={`line-${s.id}-${idx}`}
                        d={d}
                        fill="none"
                        strokeWidth="1.75"
                        strokeLinejoin="round"
                        strokeLinecap="round"
                        vectorEffect="non-scaling-stroke"
                        className={s.strokeClassName}
                      />
                    ))}
                    {/* Render visible dot markers for isolated / single-sample points */}
                    {geom.linePaths.length === 0
                      ? geom.points.map((pt) => (
                          <circle
                            key={`dot-${s.id}-${pt.index}`}
                            cx={pt.x}
                            cy={pt.y}
                            r="3"
                            className={s.dotClassName}
                          />
                        ))
                      : null}
                  </g>
                );
              })}
            </svg>
          ) : (
            <div className="absolute inset-0 flex items-center justify-center font-code-sm text-[11px] text-outline">
              {freshness === "measuring" ? "Измерение…" : "Нет данных"}
            </div>
          )}

          {referenceLabel && referenceY != null && hasAnyPoints ? (
            <span
              className="pointer-events-none absolute right-1 font-code-sm text-[9px] text-outline"
              style={{
                top: `${Math.max(0, Math.min(82, (referenceY / VIEW_HEIGHT) * 100 - 14))}%`,
              }}
            >
              {referenceLabel}
            </span>
          ) : null}

          {activeXPercent != null ? (
            <div
              className="pointer-events-none absolute bottom-0 top-0 w-px bg-on-surface/40"
              style={{ left: `${activeXPercent}%` }}
              aria-hidden
            />
          ) : null}
        </div>
      </div>

      {/* Time window footer */}
      {hasAnyPoints && timestamps.length >= 2 ? (
        <div className="flex items-center justify-between pl-8 font-code-sm text-[9px] tabular-nums text-outline">
          <span>{formatTimeShort(timestamps[0])}</span>
          <span>{formatTimeShort(timestamps[timestamps.length - 1])}</span>
        </div>
      ) : null}
    </figure>
  );
}
