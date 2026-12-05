import { bytesPerSecToBitsPerSec } from "@/shared/format/metric";

export interface TimedMetricPoint {
  at: number;
  value: number | null;
}

export interface PlotPadding {
  top: number;
  right: number;
  bottom: number;
  left: number;
}

export interface PlottedPoint {
  index: number;
  at: number;
  value: number;
  x: number;
  y: number;
}

export interface SeriesGeometry {
  linePaths: string[];
  areaPaths: string[];
  points: PlottedPoint[];
}

export interface BandwidthAxisScale {
  unit: "Kbps" | "Mbps";
  divisorBits: number;
  maxScaled: number;
  ticks: number[];
}

export const DEFAULT_PLOT_PADDING: PlotPadding = {
  top: 6,
  right: 4,
  bottom: 6,
  left: 4,
};

/**
 * Picks a clean, 0-anchored upper bound (`1, 2, 2.5, 5 × 10^n`) so minor noise
 * (e.g. 41 ms vs 42 ms ping) does not visually fill 100% of the chart height.
 */
export function niceUpperBound(maxValue: number, minCeiling: number): number {
  const safeMax = Number.isFinite(maxValue) && maxValue > 0 ? maxValue : 0;
  const target = Math.max(safeMax * 1.15, minCeiling);
  const exponent = Math.floor(Math.log10(target));
  const magnitude = 10 ** exponent;
  const fraction = target / magnitude;
  const step =
    fraction <= 1
      ? 1
      : fraction <= 2
        ? 2
        : fraction <= 2.5
          ? 2.5
          : fraction <= 5
            ? 5
            : 10;
  return step * magnitude;
}

/**
 * Computes a SINGLE shared Y-axis scale for both RX and TX series (converted
 * from wire bytes/sec to bits/sec via `× 8`). Ensures tiny TX traffic never
 * visually stretches to match large RX downloads.
 */
export function pickBandwidthAxisScale(
  rxBytesPerSec: ReadonlyArray<number | null>,
  txBytesPerSec: ReadonlyArray<number | null>,
): BandwidthAxisScale {
  let maxBits = 0;
  for (const val of rxBytesPerSec) {
    if (val != null && Number.isFinite(val) && val > 0) {
      maxBits = Math.max(maxBits, bytesPerSecToBitsPerSec(val));
    }
  }
  for (const val of txBytesPerSec) {
    if (val != null && Number.isFinite(val) && val > 0) {
      maxBits = Math.max(maxBits, bytesPerSecToBitsPerSec(val));
    }
  }

  const useMbps = maxBits >= 1_000_000;
  const unit: "Kbps" | "Mbps" = useMbps ? "Mbps" : "Kbps";
  const divisorBits = useMbps ? 1_000_000 : 1_000;
  const maxScaled = niceUpperBound(maxBits / divisorBits, useMbps ? 1 : 100);
  return {
    unit,
    divisorBits,
    maxScaled,
    ticks: [maxScaled, maxScaled / 2, 0],
  };
}

/** Formats a Y-axis tick cleanly without noisy trailing decimals. */
export function formatAxisTick(value: number): string {
  if (!Number.isFinite(value) || value === 0) {
    return "0";
  }
  if (value >= 100) {
    return String(Math.round(value));
  }
  if (value >= 10) {
    return Number.isInteger(value) ? String(value) : value.toFixed(1);
  }
  return Number.isInteger(value) ? String(value) : value.toFixed(1);
}

/**
 * Builds padded SVG line paths, area fill paths, and individual dot coordinates
 * on a shared `[0, yMax]` vertical axis and `[tMin, tMax]` time axis.
 */
export function buildSeriesGeometry(
  rawPoints: ReadonlyArray<TimedMetricPoint>,
  width: number,
  height: number,
  yMax: number,
  padding: PlotPadding = DEFAULT_PLOT_PADDING,
): SeriesGeometry {
  const timed = rawPoints
    .map((point, index) => ({ ...point, index }))
    .filter((point) => Number.isFinite(point.at));

  if (timed.length === 0 || yMax <= 0) {
    return { linePaths: [], areaPaths: [], points: [] };
  }

  const innerW = Math.max(width - padding.left - padding.right, 1);
  const innerH = Math.max(height - padding.top - padding.bottom, 1);
  const baselineY = padding.top + innerH;

  const tMin = timed[0].at;
  const tMax = timed[timed.length - 1].at;
  const tSpan = tMax - tMin;

  const linePaths: string[] = [];
  const areaPaths: string[] = [];
  const plotted: PlottedPoint[] = [];
  let segment: PlottedPoint[] = [];

  const flushSegment = () => {
    if (segment.length >= 2) {
      const line = segment
        .map(
          (pt, idx) =>
            `${idx === 0 ? "M" : "L"}${pt.x.toFixed(2)},${pt.y.toFixed(2)}`,
        )
        .join(" ");
      linePaths.push(line);
      const first = segment[0];
      const last = segment[segment.length - 1];
      areaPaths.push(
        `${line} L${last.x.toFixed(2)},${baselineY.toFixed(2)} L${first.x.toFixed(2)},${baselineY.toFixed(2)} Z`,
      );
    }
    segment = [];
  };

  for (let i = 0; i < timed.length; i += 1) {
    const pt = timed[i];
    if (pt.value == null || !Number.isFinite(pt.value) || pt.value < 0) {
      flushSegment();
      continue;
    }
    const xNorm =
      tSpan > 0
        ? (pt.at - tMin) / tSpan
        : timed.length === 1
          ? 0.5
          : i / (timed.length - 1);
    const yNorm = Math.min(Math.max(pt.value / yMax, 0), 1);
    const x = padding.left + xNorm * innerW;
    const y = baselineY - yNorm * innerH;
    const coord: PlottedPoint = {
      index: pt.index,
      at: pt.at,
      value: pt.value,
      x,
      y,
    };
    plotted.push(coord);
    segment.push(coord);
  }
  flushSegment();

  return { linePaths, areaPaths, points: plotted };
}

/**
 * Legacy-compatible gapped sparkline helper using the padded 0-anchored scale.
 */
export function buildGappedSparklinePath(
  points: TimedMetricPoint[],
  width: number,
  height: number,
): string[] {
  let maxVal = 0;
  for (const pt of points) {
    if (pt.value != null && Number.isFinite(pt.value) && pt.value > maxVal) {
      maxVal = pt.value;
    }
  }
  const yMax = maxVal > 0 ? niceUpperBound(maxVal, maxVal) : 1;
  return buildSeriesGeometry(points, width, height, yMax, {
    top: 2,
    right: 0,
    bottom: 2,
    left: 0,
  }).linePaths;
}

/** Finds the closest history index to a normalized `[0, 1]` pointer X coordinate. */
export function findNearestIndex(
  timestamps: ReadonlyArray<number>,
  normalizedX: number,
): number | null {
  if (timestamps.length === 0) {
    return null;
  }
  if (timestamps.length === 1) {
    return 0;
  }
  const clamped = Math.min(Math.max(normalizedX, 0), 1);
  const tMin = timestamps[0];
  const tMax = timestamps[timestamps.length - 1];
  const span = tMax - tMin;
  if (span <= 0) {
    return Math.round(clamped * (timestamps.length - 1));
  }
  const target = tMin + clamped * span;
  let bestIndex = 0;
  let bestDelta = Number.POSITIVE_INFINITY;
  for (let i = 0; i < timestamps.length; i += 1) {
    const delta = Math.abs(timestamps[i] - target);
    if (delta < bestDelta) {
      bestDelta = delta;
      bestIndex = i;
    }
  }
  return bestIndex;
}
