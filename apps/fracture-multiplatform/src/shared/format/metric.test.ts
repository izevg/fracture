import { describe, expect, it } from "vitest";

import {
  deriveMetricFreshness,
  formatBitrateValue,
  formatPingValue,
  formatTotalTraffic,
  logsEmptyHint,
  metricsEmptyHint,
} from "@/shared/format/metric";
import type { RuntimeMetricsSnapshot } from "@/types";

function sample(partial: Partial<RuntimeMetricsSnapshot>): RuntimeMetricsSnapshot {
  return {
    ping_ms: null,
    rx_bytes_total: 0,
    tx_bytes_total: 0,
    rx_bps: null,
    tx_bps: null,
    sampled_at: Date.now(),
    source: "unavailable",
    stale: false,
    ...partial,
  };
}

describe("metricFormat", () => {
  it("returns no_data when disconnected", () => {
    expect(deriveMetricFreshness(null, false, false)).toBe("no_data");
  });

  it("returns live for active non-stale samples", () => {
    const freshness = deriveMetricFreshness(
      sample({
        source: "xray_stats",
        rx_bps: 1_000_000,
        stale: false,
      }),
      true,
      false,
    );
    expect(freshness).toBe("live");
  });

  it("maps os_fallback samples to no_data, not live", () => {
    const freshness = deriveMetricFreshness(
      sample({ source: "os_fallback", rx_bytes_total: 5_000, rx_bps: 10 }),
      true,
      false,
    );
    expect(freshness).toBe("no_data");
  });

  it("maps process_counters samples with bytes to live", () => {
    const freshness = deriveMetricFreshness(
      sample({ source: "process_counters", rx_bytes_total: 5_000, rx_bps: 10, stale: false }),
      true,
      false,
    );
    expect(freshness).toBe("live");
  });

  it("returns stale when snapshot is marked stale", () => {
    const freshness = deriveMetricFreshness(
      sample({
        source: "xray_stats",
        stale: true,
      }),
      true,
      false,
    );
    expect(freshness).toBe("stale");
  });

  it("formats ping and bitrate for UI tiles", () => {
    expect(formatPingValue(42)).toBe("42");
    expect(formatPingValue(null)).toBe("—");
    expect(formatBitrateValue(2_500_000)).toBe("2.5");
    expect(formatTotalTraffic(1_572_864)).toBe("1.5 MB");
  });

  it("returns distinct metrics empty hints by connection and freshness", () => {
    expect(metricsEmptyHint("no_data", false)).toBe(
      "Подключитесь, чтобы увидеть телеметрию",
    );
    expect(metricsEmptyHint("measuring", true)).toBe("Сбор метрик…");
    expect(metricsEmptyHint("stale", true)).toContain("устаревш");
    expect(metricsEmptyHint("no_data", true)).toBe("Измерение…");
    expect(metricsEmptyHint("live", true)).toBe("");
    expect(metricsEmptyHint("live", true, "IPC timeout")).toContain(
      "Не удалось получить метрики",
    );
  });

  it("returns logs empty hints for connect, wait, and error states", () => {
    expect(
      logsEmptyHint({ connected: false, hasLogError: false, hasEvents: false }),
    ).toContain("после подключения");
    expect(
      logsEmptyHint({ connected: true, hasLogError: false, hasEvents: false }),
    ).toBe("Ожидание событий…");
    expect(
      logsEmptyHint({ connected: true, hasLogError: true, hasEvents: false }),
    ).toContain("переподключаемся");
    expect(
      logsEmptyHint({ connected: true, hasLogError: false, hasEvents: true }),
    ).toBe("");
  });
});
