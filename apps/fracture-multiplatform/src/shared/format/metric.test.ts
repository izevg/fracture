import { describe, expect, it } from "vitest";

import {
  bytesPerSecToBitsPerSec,
  bytesPerSecToMbps,
  computePingStats,
  deriveMetricFreshness,
  formatBitrateParts,
  formatBitrateValue,
  formatBytesRate,
  formatPingValue,
  formatPingWithUnit,
  formatRelativeAge,
  formatSessionUptime,
  formatTotalTraffic,
  isMeasurementStale,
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

  it("converts bytes/sec wire rates to bits/sec accurately (8x factor)", () => {
    expect(bytesPerSecToBitsPerSec(125_000)).toBe(1_000_000);
    expect(bytesPerSecToMbps(2_500_000)).toBe(20);
    expect(formatBitrateValue(2_500_000)).toBe("20.0");
    expect(formatBitrateValue(125_000)).toBe("1.0");
    expect(formatBitrateValue(null)).toBe("—");
  });

  it("scales bitrate units cleanly without sub-Mbps 0.0 underflow", () => {
    expect(formatBitrateParts(null)).toEqual({ value: "—", unit: "" });
    expect(formatBitrateParts(0)).toEqual({ value: "0", unit: "Kbps" });
    expect(formatBitrateParts(50)).toEqual({ value: "400", unit: "bps" });
    expect(formatBitrateParts(25_000)).toEqual({ value: "200", unit: "Kbps" });
    expect(formatBitrateParts(1_500_000)).toEqual({ value: "12.0", unit: "Mbps" });
    expect(formatBitrateParts(250_000_000)).toEqual({ value: "2.00", unit: "Gbps" });
    expect(formatBytesRate(25_000)).toBe("200 Kbps");
    expect(formatBytesRate(null)).toBe("—");
  });

  it("formats ping without dangling units on missing values", () => {
    expect(formatPingValue(42)).toBe("42");
    expect(formatPingValue(null)).toBe("—");
    expect(formatPingWithUnit(42)).toBe("42 мс");
    expect(formatPingWithUnit(null)).toBe("—");
    expect(formatTotalTraffic(1_572_864)).toBe("1.5 MB");
  });

  it("computes real average/min/max ping statistics over session history", () => {
    expect(computePingStats([])).toEqual({
      latest: null,
      avg: null,
      min: null,
      max: null,
      count: 0,
    });
    expect(
      computePingStats([
        { ping_ms: 30 },
        { ping_ms: null },
        { ping_ms: 60 },
        { ping_ms: 90 },
      ]),
    ).toEqual({
      latest: 90,
      avg: 60,
      min: 30,
      max: 90,
      count: 3,
    });
  });

  it("formats session uptime and relative measurement age", () => {
    const now = 1_700_000_125_000;
    expect(formatSessionUptime(now - 65_000, now)).toBe("01:05");
    expect(formatSessionUptime(now - 3_665_000, now)).toBe("1:01:05");
    expect(formatSessionUptime(null, now)).toBe("—");

    expect(formatRelativeAge(now - 3_000, now)).toBe("только что");
    expect(formatRelativeAge(now - 25_000, now)).toBe("25 с назад");
    expect(formatRelativeAge(now - 180_000, now)).toBe("3 мин назад");
    expect(formatRelativeAge(null, now)).toBe("не измерялось");
    expect(isMeasurementStale(now - 60_000, now)).toBe(false);
    expect(isMeasurementStale(now - 301_000, now)).toBe(true);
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
