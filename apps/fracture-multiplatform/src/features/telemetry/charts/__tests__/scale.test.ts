import { describe, expect, it } from "vitest";

import {
  buildSeriesGeometry,
  findNearestIndex,
  formatAxisTick,
  niceUpperBound,
  pickBandwidthAxisScale,
} from "../scale";

describe("telemetry chart scaling and geometry", () => {
  it("picks 0-anchored nice upper bounds so minor jitter does not fill 100% height", () => {
    expect(niceUpperBound(42, 50)).toBe(50);
    expect(niceUpperBound(88, 50)).toBe(200);
    expect(niceUpperBound(18, 10)).toBe(25);
    expect(niceUpperBound(0, 50)).toBe(50);
  });

  it("shares ONE vertical unit & ceiling across both RX and TX series (bytes/s * 8)", () => {
    // 10 MB/s RX = 80 Mbps, 50 KB/s TX = 0.4 Mbps -> shared Mbps axis so TX stays tiny
    const mbps = pickBandwidthAxisScale([10_000_000], [50_000]);
    expect(mbps.unit).toBe("Mbps");
    expect(mbps.divisorBits).toBe(1_000_000);
    expect(mbps.maxScaled).toBe(100);
    expect(mbps.ticks).toEqual([100, 50, 0]);

    // Low traffic stays in Kbps rather than showing 0.0 Mbps
    const kbps = pickBandwidthAxisScale([25_000], [10_000]);
    expect(kbps.unit).toBe("Kbps");
    expect(kbps.divisorBits).toBe(1_000);
    expect(kbps.maxScaled).toBe(250);
  });

  it("preserves single isolated points for dot rendering while breaking line segments on nulls", () => {
    const geom = buildSeriesGeometry(
      [
        { at: 1_000, value: 40 },
        { at: 2_000, value: null },
        { at: 3_000, value: 80 },
        { at: 4_000, value: 60 },
      ],
      100,
      50,
      100,
    );
    expect(geom.points).toHaveLength(3);
    expect(geom.linePaths).toHaveLength(1);
    expect(geom.areaPaths).toHaveLength(1);
    // Padded top/bottom prevents peak clipping at y=0 or y=height
    for (const pt of geom.points) {
      expect(pt.y).toBeGreaterThan(0);
      expect(pt.y).toBeLessThan(50);
    }
  });

  it("centers a single-sample session instead of collapsing to x=0", () => {
    const geom = buildSeriesGeometry([{ at: 1_000, value: 50 }], 100, 50, 100);
    expect(geom.points).toHaveLength(1);
    expect(geom.points[0]?.x).toBeCloseTo(50, 1);
    expect(geom.linePaths).toHaveLength(0);
  });

  it("finds nearest history index for hover/keyboard crosshair inspection", () => {
    expect(findNearestIndex([], 0.5)).toBeNull();
    expect(findNearestIndex([1000], 0.2)).toBe(0);
    expect(findNearestIndex([1000, 2000, 4000], 0.0)).toBe(0);
    expect(findNearestIndex([1000, 2000, 4000], 0.35)).toBe(1);
    expect(findNearestIndex([1000, 2000, 4000], 0.95)).toBe(2);
    expect(formatAxisTick(0)).toBe("0");
    expect(formatAxisTick(2.5)).toBe("2.5");
    expect(formatAxisTick(120.4)).toBe("120");
  });
});
