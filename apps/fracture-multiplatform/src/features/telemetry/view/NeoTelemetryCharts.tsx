import * as React from "react";

import { TelemetryChartCard } from "@/features/telemetry/charts/TelemetryChartCard";
import {
  buildGappedSparklinePath,
  niceUpperBound,
  pickBandwidthAxisScale,
  type TimedMetricPoint,
} from "@/features/telemetry/charts/scale";
import {
  bytesPerSecToBitsPerSec,
  computePingStats,
  formatPingValue,
  metricFreshnessTitle,
} from "@/shared/format/metric";
import { cn } from "@/shared/ui/utils";
import type { MetricFreshness, MetricsHistoryPoint } from "@/types";

export { buildGappedSparklinePath, type TimedMetricPoint };

export interface NeoTelemetryChartsProps
  extends React.HTMLAttributes<HTMLDivElement> {
  history: MetricsHistoryPoint[];
  freshness?: MetricFreshness;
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

export const NeoTelemetryCharts = React.forwardRef<
  HTMLDivElement,
  NeoTelemetryChartsProps
>(({ className, history, freshness = "live", ...props }, ref) => {
  const effectiveHistory = freshness === "no_data" ? [] : history;
  const pingPoints = React.useMemo(
    () => toTimed(effectiveHistory, (point) => point.ping_ms),
    [effectiveHistory],
  );
  const pingStats = React.useMemo(
    () => computePingStats(effectiveHistory),
    [effectiveHistory],
  );
  const pingYMax = React.useMemo(
    () => niceUpperBound(pingStats.max ?? 0, 50),
    [pingStats.max],
  );
  const pingTicks = React.useMemo(
    () => [pingYMax, pingYMax / 2, 0],
    [pingYMax],
  );

  const bwScale = React.useMemo(
    () =>
      pickBandwidthAxisScale(
        effectiveHistory.map((p) => p.rx_bps),
        effectiveHistory.map((p) => p.tx_bps),
      ),
    [effectiveHistory],
  );

  const rxScaledPoints = React.useMemo(
    () =>
      toTimed(effectiveHistory, (point) =>
        point.rx_bps != null
          ? bytesPerSecToBitsPerSec(point.rx_bps) / bwScale.divisorBits
          : null,
      ),
    [effectiveHistory, bwScale.divisorBits],
  );

  const txScaledPoints = React.useMemo(
    () =>
      toTimed(effectiveHistory, (point) =>
        point.tx_bps != null
          ? bytesPerSecToBitsPerSec(point.tx_bps) / bwScale.divisorBits
          : null,
      ),
    [effectiveHistory, bwScale.divisorBits],
  );

  const formatScaledBw = React.useCallback(
    (value: number | null) => {
      if (value == null || !Number.isFinite(value)) return "—";
      const digits = value < 10 ? 2 : value < 100 ? 1 : 0;
      return `${value.toFixed(digits)} ${bwScale.unit}`;
    },
    [bwScale.unit],
  );

  const pingSummary =
    pingStats.count > 0 && pingStats.min != null && pingStats.avg != null && pingStats.max != null
      ? `мин ${pingStats.min} · ср ${pingStats.avg} · макс ${pingStats.max} мс`
      : undefined;

  const freshnessLabel = metricFreshnessTitle(freshness);

  return (
    <div
      ref={ref}
      className={cn("flex flex-col gap-3", className)}
      title={freshnessLabel}
      aria-label={`Диагностика телеметрии. ${freshnessLabel}`}
      {...props}
    >
      <TelemetryChartCard
        title="Пинг"
        unit="мс"
        yMax={pingYMax}
        ticks={pingTicks}
        referenceValue={pingStats.avg}
        referenceLabel={pingStats.avg != null ? `ср ${pingStats.avg}` : undefined}
        summaryText={pingSummary}
        freshness={freshness}
        height={84}
        testId="sparkline-ping"
        ariaSummary={`График задержки. ${pingSummary ?? freshnessLabel}`}
        series={[
          {
            id: "ping",
            label: "PING",
            points: pingPoints,
            strokeClassName: "stroke-primary-fixed",
            fillClassName: "fill-primary-fixed/10",
            dotClassName: "bg-primary-fixed fill-primary-fixed",
            formatValue: (v) =>
              v == null ? "—" : `${formatPingValue(v)} мс`,
          },
        ]}
      />

      <TelemetryChartCard
        title="Скорость RX / TX"
        unit={bwScale.unit}
        yMax={bwScale.maxScaled}
        ticks={bwScale.ticks}
        freshness={freshness}
        height={96}
        testId="sparkline-combined"
        ariaSummary={`График скорости загрузки и отдачи в ${bwScale.unit}. ${freshnessLabel}`}
        series={[
          {
            id: "rx",
            label: "RX",
            points: rxScaledPoints,
            strokeClassName: "stroke-tertiary-fixed",
            fillClassName: "fill-tertiary-fixed/12",
            dotClassName: "bg-tertiary-fixed fill-tertiary-fixed",
            formatValue: formatScaledBw,
          },
          {
            id: "tx",
            label: "TX",
            points: txScaledPoints,
            strokeClassName: "stroke-secondary-fixed",
            fillClassName: "fill-secondary-fixed/10",
            dotClassName: "bg-secondary-fixed fill-secondary-fixed",
            formatValue: formatScaledBw,
          },
        ]}
      />
    </div>
  );
});

NeoTelemetryCharts.displayName = "NeoTelemetryCharts";
