import type { MetricFreshness, RuntimeMetricsSnapshot } from "@/types";

export const PATH_METRICS_STALE_AFTER_MS = 300_000;

export function deriveMetricFreshness(
  snapshot: RuntimeMetricsSnapshot | null,
  connected: boolean,
  loading = false,
): MetricFreshness {
  if (!connected) {
    return "no_data";
  }

  if (!snapshot) {
    return loading ? "measuring" : "no_data";
  }

  // OS counters are not tunnel metrics: never present them as live data.
  if (snapshot.source === "os_fallback") {
    return "no_data";
  }

  const hasData =
    snapshot.source !== "unavailable" ||
    snapshot.ping_ms != null ||
    snapshot.rx_bytes_total > 0 ||
    snapshot.tx_bytes_total > 0 ||
    snapshot.rx_bps != null ||
    snapshot.tx_bps != null;

  if (!hasData) {
    return loading ? "measuring" : "no_data";
  }

  if (snapshot.stale) {
    return "stale";
  }

  return "live";
}

export function metricFreshnessTitle(freshness: MetricFreshness): string {
  switch (freshness) {
    case "no_data":
      return "Нет данных";
    case "measuring":
      return "Измерение…";
    case "live":
      return "Актуальные данные";
    case "stale":
      return "Устаревшие данные";
  }
}

export function formatPingValue(pingMs: number | null | undefined): string {
  if (pingMs == null || !Number.isFinite(pingMs) || pingMs < 0) {
    return "—";
  }
  return String(Math.round(pingMs));
}

export function formatPingWithUnit(pingMs: number | null | undefined): string {
  const value = formatPingValue(pingMs);
  return value === "—" ? value : `${value} мс`;
}

/** Converts bytes/second (wire unit of `rx_bps` / `tx_bps`) to bits/second. */
export function bytesPerSecToBitsPerSec(bytesPerSec: number): number {
  return bytesPerSec * 8;
}

/** Converts bytes/second to megabits/second (decimal Mbps). */
export function bytesPerSecToMbps(bytesPerSec: number): number {
  return (bytesPerSec * 8) / 1_000_000;
}

/** Formats bytes/second as decimal Mbps string (e.g. `1_250_000` B/s → `"10.0"`). */
export function formatBitrateValue(
  bytesPerSec: number | null | undefined,
): string {
  if (bytesPerSec == null || !Number.isFinite(bytesPerSec) || bytesPerSec < 0) {
    return "—";
  }
  return bytesPerSecToMbps(bytesPerSec).toFixed(1);
}

export interface FormattedBitrateParts {
  value: string;
  unit: string;
}

/**
 * Adaptive bitrate formatter from bytes/second to human-readable bits/second
 * (`bps` / `Kbps` / `Mbps` / `Gbps`). Avoids sub-Mbps `0.0 Mbps` underflow.
 */
export function formatBitrateParts(
  bytesPerSec: number | null | undefined,
): FormattedBitrateParts {
  if (bytesPerSec == null || !Number.isFinite(bytesPerSec) || bytesPerSec < 0) {
    return { value: "—", unit: "" };
  }
  const bitsPerSec = bytesPerSecToBitsPerSec(bytesPerSec);
  if (bitsPerSec === 0) {
    return { value: "0", unit: "Kbps" };
  }
  if (bitsPerSec < 1_000) {
    return { value: String(Math.round(bitsPerSec)), unit: "bps" };
  }
  if (bitsPerSec < 1_000_000) {
    const kbps = bitsPerSec / 1_000;
    return {
      value: kbps < 10 ? kbps.toFixed(1) : String(Math.round(kbps)),
      unit: "Kbps",
    };
  }
  if (bitsPerSec < 1_000_000_000) {
    const mbps = bitsPerSec / 1_000_000;
    const digits = mbps < 10 ? 2 : mbps < 100 ? 1 : 0;
    return { value: mbps.toFixed(digits), unit: "Mbps" };
  }
  return {
    value: (bitsPerSec / 1_000_000_000).toFixed(2),
    unit: "Gbps",
  };
}

/** Formats bytes/second as a combined bitrate string (`"12.5 Mbps"`, `"320 Kbps"`, `"—"`). */
export function formatBytesRate(
  bytesPerSec: number | null | undefined,
): string {
  const { value, unit } = formatBitrateParts(bytesPerSec);
  return unit ? `${value} ${unit}` : value;
}

export function formatTotalTraffic(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes <= 0) {
    return "—";
  }
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  const precision = value >= 10 || unitIndex === 0 ? 0 : 1;
  return `${value.toFixed(precision)} ${units[unitIndex]}`;
}

export interface PingWindowStats {
  latest: number | null;
  avg: number | null;
  min: number | null;
  max: number | null;
  count: number;
}

/** Computes exact latest/min/avg/max ping statistics over a session history window. */
export function computePingStats(
  history: ReadonlyArray<{ ping_ms: number | null | undefined }>,
): PingWindowStats {
  let sum = 0;
  let count = 0;
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  let latest: number | null = null;
  for (const point of history) {
    const value = point.ping_ms;
    if (value == null || !Number.isFinite(value) || value < 0) {
      continue;
    }
    sum += value;
    count += 1;
    if (value < min) min = value;
    if (value > max) max = value;
    latest = value;
  }
  if (count === 0) {
    return { latest: null, avg: null, min: null, max: null, count: 0 };
  }
  return {
    latest: latest != null ? Math.round(latest) : null,
    avg: Math.round(sum / count),
    min: Math.round(min),
    max: Math.round(max),
    count,
  };
}

/** Formats session uptime from `connectedSinceMs` to `nowMs`. */
export function formatSessionUptime(
  connectedSinceMs: number | null | undefined,
  nowMs = Date.now(),
): string {
  if (
    connectedSinceMs == null ||
    !Number.isFinite(connectedSinceMs) ||
    connectedSinceMs <= 0
  ) {
    return "—";
  }
  const totalSeconds = Math.max(0, Math.floor((nowMs - connectedSinceMs) / 1_000));
  const hours = Math.floor(totalSeconds / 3_600);
  const minutes = Math.floor((totalSeconds % 3_600) / 60);
  const seconds = totalSeconds % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  if (hours > 0) {
    return `${hours}:${pad(minutes)}:${pad(seconds)}`;
  }
  return `${pad(minutes)}:${pad(seconds)}`;
}

/** Human-readable relative freshness age for probe measurements. */
export function formatRelativeAge(
  measuredAtMs: number | null | undefined,
  nowMs = Date.now(),
): string {
  if (measuredAtMs == null || !Number.isFinite(measuredAtMs) || measuredAtMs <= 0) {
    return "не измерялось";
  }
  const ageSec = Math.max(0, Math.floor((nowMs - measuredAtMs) / 1_000));
  if (ageSec < 10) {
    return "только что";
  }
  if (ageSec < 60) {
    return `${ageSec} с назад`;
  }
  const ageMin = Math.floor(ageSec / 60);
  if (ageMin < 60) {
    return `${ageMin} мин назад`;
  }
  const ageHours = Math.floor(ageMin / 60);
  return `${ageHours} ч назад`;
}

export function isMeasurementStale(
  measuredAtMs: number | null | undefined,
  nowMs = Date.now(),
  staleAfterMs = PATH_METRICS_STALE_AFTER_MS,
): boolean {
  if (measuredAtMs == null || !Number.isFinite(measuredAtMs) || measuredAtMs <= 0) {
    return false;
  }
  return nowMs - measuredAtMs > staleAfterMs;
}

export function metricsEmptyHint(
  freshness: MetricFreshness,
  connected: boolean,
  metricsError?: string | null,
): string {
  if (!connected) {
    return "Подключитесь, чтобы увидеть телеметрию";
  }

  if (metricsError?.trim()) {
    return "Не удалось получить метрики. Переподключитесь или проверьте runtime Xray.";
  }

  switch (freshness) {
    case "measuring":
      return "Сбор метрик…";
    case "stale":
      return "Данные могут быть устаревшими — переподключитесь при расхождении";
    case "no_data":
      return "Измерение…";
    case "live":
      return "";
  }
}

export interface LogsEmptyHintInput {
  connected: boolean;
  hasLogError: boolean;
  hasEvents: boolean;
}

export function logsEmptyHint({
  connected,
  hasLogError,
  hasEvents,
}: LogsEmptyHintInput): string {
  if (hasEvents) {
    return "";
  }

  if (hasLogError) {
    return connected
      ? "Поток логов временно недоступен — переподключаемся…"
      : "Логи появятся после подключения или при ошибке запуска";
  }

  if (!connected) {
    return "Логи появятся после подключения или при ошибке запуска";
  }

  return "Ожидание событий…";
}
