import type { LogEvent, LogLevel } from "@/types";

export function formatLogLevelPrefix(level: LogLevel): string {
  switch (level) {
    case "debug":
      return "[DEBUG]";
    case "info":
      return "[INFO]";
    case "warn":
      return "[WARN]";
    case "error":
      return "[ERROR]";
  }
}

export function formatLogEventLine(event: LogEvent, includePrefix = true): string {
  if (!includePrefix) {
    return event.message;
  }
  return `${formatLogLevelPrefix(event.level)} ${event.message}`;
}
