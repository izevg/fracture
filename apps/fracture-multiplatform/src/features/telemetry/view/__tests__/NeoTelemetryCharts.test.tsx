import { describe, expect, it } from "vitest";

import { buildGappedSparklinePath } from "@/features/telemetry/view/NeoTelemetryCharts";

describe("NeoTelemetryCharts gaps", () => {
  it("breaks the path on null segments and uses sampled_at for x", () => {
    const paths = buildGappedSparklinePath(
      [
        { at: 1_000, value: 10 },
        { at: 2_000, value: 20 },
        { at: 3_000, value: null },
        { at: 4_000, value: 30 },
        { at: 5_000, value: 40 },
      ],
      100,
      40,
    );

    expect(paths).toHaveLength(2);
    expect(paths[0]).toContain("M");
    expect(paths[0]).toContain("L");
    expect(paths[1]).toContain("M");
    expect(paths[0]?.startsWith("M0.00")).toBe(true);
    expect(paths[1]).not.toEqual(paths[0]);
  });

  it("does not interpolate a single leftover point after a gap", () => {
    expect(
      buildGappedSparklinePath(
        [
          { at: 1, value: 1 },
          { at: 2, value: 2 },
          { at: 3, value: null },
          { at: 4, value: 9 },
        ],
        100,
        40,
      ),
    ).toHaveLength(1);
  });
});
