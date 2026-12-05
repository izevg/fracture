import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";

import { isAppForeground, subscribeAppForeground } from "@/shared/platform/appForeground";
import * as api from "@/shared/ipc/tauri";
import { formatLogEventLine } from "@/shared/format/log";
import type { LogEvent, LogLevel, LogSource } from "@/types";

import { redactLogText } from "./logs/redactLogText";

const MAX_EVENTS = 500;
const DEFAULT_POLL_MS = 2000;
const DEFAULT_POLL_LIMIT = 100;
/** Clears stuck poll locks after hung IPC (wake / dead service). */
export const LOG_STREAM_POLL_TIMEOUT_MS = 10_000;
const TRANSIENT_TRANSPORT_ERROR_MARKERS = [
  "connection to fracture service closed unexpectedly",
  "fracture service is not running",
  "unsupported on this platform",
  "expected ipc payload was missing",
  "invalid response from fracture service",
  "log stream poll timed out",
];

function isTransientTransportError(message: string): boolean {
  const normalized = message.toLowerCase();
  return TRANSIENT_TRANSPORT_ERROR_MARKERS.some((marker) =>
    normalized.includes(marker),
  );
}

/** Module-level lock — shared across hook instances so wake reset can clear deadlock. */
let logPolling = false;
let logPollGeneration = 0;
const logResetListeners = new Set<() => void>();

function notifyLogReset(): void {
  for (const listener of logResetListeners) {
    listener();
  }
}

/** Abort in-flight poll bookkeeping and allow the next poll immediately. */
export function resetLogStream(): void {
  logPolling = false;
  logPollGeneration += 1;
  notifyLogReset();
}

/** Test helper — exposes module polling flag (falsifies sticky deadlock). */
export function __isLogStreamPollingForTests(): boolean {
  return logPolling;
}

/**
 * Race an IPC promise against a wall-clock timeout.
 * Tauri `invoke` may not accept AbortSignal — AbortController is for local
 * cancel semantics + race bookkeeping only.
 */
async function raceWithTimeout<T>(
  promise: Promise<T>,
  ms: number,
  controller: AbortController,
): Promise<T> {
  let timeoutId: ReturnType<typeof setTimeout> | undefined;
  const timeoutPromise = new Promise<never>((_, reject) => {
    timeoutId = window.setTimeout(() => {
      controller.abort();
      reject(new Error("log stream poll timed out"));
    }, ms);
  });
  try {
    return await Promise.race([promise, timeoutPromise]);
  } finally {
    if (timeoutId != null) {
      window.clearTimeout(timeoutId);
    }
  }
}

export interface UseLogStreamOptions {
  platform: "desktop" | "mobile";
  pollIntervalMs?: number;
  /** Max events requested per IPC tail call (default 100). */
  pollLimit?: number;
  sources?: LogSource[];
  levels?: LogLevel[];
  enabled?: boolean;
}

export function mergeLogEvents(
  prev: LogEvent[],
  incoming: LogEvent[],
  maxEvents = MAX_EVENTS,
): LogEvent[] {
  const byId = new Map<number, LogEvent>();
  for (const event of prev) {
    byId.set(event.id, event);
  }
  for (const event of incoming) {
    byId.set(event.id, event);
  }
  const merged = Array.from(byId.values()).sort((a, b) => a.id - b.id);
  if (merged.length <= maxEvents) {
    return merged;
  }
  return merged.slice(merged.length - maxEvents);
}

export { formatLogEventLine, formatLogLevelPrefix } from "@/shared/format/log";

function useLogStreamForeground(): boolean {
  return useSyncExternalStore(
    subscribeAppForeground,
    isAppForeground,
    isAppForeground,
  );
}

export function useLogStream({
  platform,
  pollIntervalMs = DEFAULT_POLL_MS,
  pollLimit = DEFAULT_POLL_LIMIT,
  sources,
  levels,
  enabled = true,
}: UseLogStreamOptions) {
  const [events, setEvents] = useState<LogEvent[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [autoScrollLocked, setAutoScrollLocked] = useState(false);
  const cursorRef = useRef<number | undefined>(undefined);
  const foreground = useLogStreamForeground();

  const fetchTail = useCallback(async (): Promise<void> => {
    if (logPolling) {
      return;
    }

    logPolling = true;
    const generation = logPollGeneration;
    // Tauri invoke may not accept AbortSignal — local cancel + race bookkeeping only.
    const controller = new AbortController();
    try {
      const response = await raceWithTimeout(
        platform === "desktop"
          ? api.tailLogs({
              afterId: cursorRef.current ?? null,
              limit: pollLimit,
              sources,
              levels,
            })
          : api.getAndroidVpnLogs({
              afterId: cursorRef.current ?? null,
              limit: pollLimit,
              sources,
              levels,
            }),
        LOG_STREAM_POLL_TIMEOUT_MS,
        controller,
      );

      if (controller.signal.aborted || generation !== logPollGeneration) {
        return;
      }

      if (response.next_cursor != null) {
        cursorRef.current = response.next_cursor;
      } else if (response.events.length > 0) {
        const last = response.events[response.events.length - 1];
        cursorRef.current = last.id;
      }

      if (response.events.length > 0) {
        setEvents((prev) => mergeLogEvents(prev, response.events));
      }
      setError(null);
    } catch (pollError) {
      if (generation !== logPollGeneration) {
        return;
      }
      if (controller.signal.aborted) {
        setError(null);
        return;
      }
      const message =
        pollError instanceof Error ? pollError.message : String(pollError);
      if (!isTransientTransportError(message)) {
        setError(message);
      } else {
        setError(null);
      }
    } finally {
      // Clear this poll's lock when generation still owns the slot (timeout included).
      if (generation === logPollGeneration) {
        logPolling = false;
      }
    }
  }, [platform, pollLimit, sources, levels]);

  useEffect(() => {
    const onReset = () => {
      cursorRef.current = undefined;
      setEvents([]);
      void fetchTail();
    };
    logResetListeners.add(onReset);
    return () => {
      logResetListeners.delete(onReset);
    };
  }, [fetchTail]);

  useEffect(() => {
    if (!enabled || !foreground) {
      return;
    }

    void fetchTail();
    const intervalId = window.setInterval(() => {
      void fetchTail();
    }, pollIntervalMs);
    return () => window.clearInterval(intervalId);
  }, [enabled, foreground, fetchTail, pollIntervalMs]);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      cursorRef.current = undefined;
      setEvents([]);
      await fetchTail();
    } finally {
      setLoading(false);
    }
  }, [fetchTail]);

  const copySanitizedLines = useCallback(async () => {
    const text = events.map((event) => formatLogEventLine(event)).join("\n");
    await navigator.clipboard.writeText(redactLogText(text));
  }, [events]);

  return {
    events,
    loading,
    error,
    autoScrollLocked,
    setAutoScrollLocked,
    refresh,
    copySanitizedLines,
  };
}
