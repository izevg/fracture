import type { MetricFreshness, RuntimeMetricsSnapshot } from "@/types";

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
  if (pingMs == null) {
    return "—";
  }
  return String(pingMs);
}

export function formatBitrateValue(bps: number | null | undefined): string {
  if (bps == null) {
    return "—";
  }
  return (bps / 1_000_000).toFixed(1);
}

export function formatTotalTraffic(bytes: number | null | undefined): string {
  if (bytes == null || bytes <= 0) {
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

export function formatBytesRate(bps: number | null | undefined): string {
  if (bps == null) {
    return "—";
  }
  if (bps >= 1_000_000) {
    return `${(bps / 1_000_000).toFixed(1)} Mbps`;
  }
  if (bps >= 1_000) {
    return `${(bps / 1_000).toFixed(1)} Kbps`;
  }
  return `${bps} bps`;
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
