import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";

import { isAppForeground, subscribeAppForeground } from "@/shared/platform/appForeground";
import { isStaleSeq } from "@/features/connection";
import { deriveMetricFreshness } from "@/shared/format/metric";
import * as api from "@/shared/ipc/tauri";
import type { MetricsHistoryPoint, RuntimeMetricsSnapshot } from "@/types";

const DEFAULT_POLL_MS = 3_000;
const BACKGROUND_POLL_MS = 60_000;
/** Poll only when Android push listener registration failed. */
export const MOBILE_PUSH_FALLBACK_POLL_MS = 10_000;
const HISTORY_CAPACITY = 60;
/** Same-session seq regression after a gap this long is a restarted sampler. */
export const SEQ_REGRESSION_GAP_MS = 10_000;
/** Clears stuck poll locks after hung IPC (wake / dead service). */
export const METRICS_STREAM_POLL_TIMEOUT_MS = 10_000;
const TRANSIENT_TRANSPORT_ERROR_MARKERS = [
  "connection to fracture service closed unexpectedly",
  "fracture service is not running",
  "unsupported on this platform",
  "expected ipc payload was missing",
  "invalid response from fracture service",
  "metrics stream poll timed out",
];

function isTransientTransportError(message: string): boolean {
  const normalized = message.toLowerCase();
  return TRANSIENT_TRANSPORT_ERROR_MARKERS.some((marker) =>
    normalized.includes(marker),
  );
}

type MetricsSample = RuntimeMetricsSnapshot & {
  session_id?: string;
  seq?: number;
};

interface MetricsStoreState {
  snapshot: RuntimeMetricsSnapshot | null;
  history: MetricsHistoryPoint[];
  loading: boolean;
  error: string | null;
  sessionId: string | null;
  lastSeq: number | null;
  /** Stream was stopped: the next committed sample restarts the history. */
  resetPending: boolean;
}

interface MetricsSubscriber {
  platform: "desktop" | "mobile";
  connected: boolean;
}

let storeState: MetricsStoreState = {
  snapshot: null,
  history: [],
  loading: false,
  error: null,
  sessionId: null,
  lastSeq: null,
  resetPending: false,
};

const listeners = new Set<() => void>();
const subscribers = new Map<symbol, MetricsSubscriber>();

let pollIntervalId: ReturnType<typeof setInterval> | null = null;
let polling = false;
let pollGeneration = 0;
let foregroundPollMs = DEFAULT_POLL_MS;
let backgroundPollMs = BACKGROUND_POLL_MS;
let mobilePushUnlisten: (() => void) | null = null;
let mobilePushActive = false;
let mobilePushStarting = false;
/** Bumped on every stop; a stale start must undo its own registration. */
let mobilePushGeneration = 0;
let mobileFallbackActive = false;

function emit(): void {
  for (const listener of listeners) {
    listener();
  }
}

function getStoreSnapshot(): MetricsStoreState {
  return storeState;
}

function subscribeStore(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function shouldPoll(): boolean {
  for (const subscriber of subscribers.values()) {
    if (subscriber.connected) {
      return true;
    }
  }
  return false;
}

function activePlatform(): "desktop" | "mobile" {
  for (const subscriber of subscribers.values()) {
    if (subscriber.connected) {
      return subscriber.platform;
    }
  }
  const first = subscribers.values().next().value;
  return first?.platform ?? "desktop";
}

function currentPollIntervalMs(): number {
  return isAppForeground() ? foregroundPollMs : backgroundPollMs;
}

function appendHistory(snapshot: RuntimeMetricsSnapshot): MetricsHistoryPoint[] {
  const point: MetricsHistoryPoint = {
    ping_ms: snapshot.ping_ms ?? null,
    rx_bps: snapshot.rx_bps ?? null,
    tx_bps: snapshot.tx_bps ?? null,
    sampled_at: snapshot.sampled_at,
  };
  const last = storeState.history.at(-1);
  if (last?.sampled_at === point.sampled_at) {
    return [...storeState.history.slice(0, -1), point];
  }
  const next = [...storeState.history, point];
  if (next.length > HISTORY_CAPACITY) {
    return next.slice(next.length - HISTORY_CAPACITY);
  }
  return next;
}

/**
 * Race invoke against a local timeout. Tauri `invoke` may not accept AbortSignal,
 * so AbortController is only for local cancel semantics + race bookkeeping.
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
      reject(new Error("metrics stream poll timed out"));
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

async function pollMetrics(): Promise<void> {
  if (!shouldPoll() || polling) {
    return;
  }

  polling = true;
  const controller = new AbortController();
  const generation = pollGeneration;
  try {
    // AbortSignal is not passed to invoke — local cancel / late-resolve guard only.
    const snapshot = await raceWithTimeout(
      activePlatform() === "desktop"
        ? api.getMetrics()
        : api.getAndroidVpnMetrics(),
      METRICS_STREAM_POLL_TIMEOUT_MS,
      controller,
    );
    if (controller.signal.aborted || generation !== pollGeneration) {
      return;
    }
    commitSnapshot(snapshot);
  } catch (pollError) {
    if (generation !== pollGeneration) {
      return;
    }
    if (controller.signal.aborted) {
      storeState = {
        ...storeState,
        loading: false,
        error: null,
      };
      return;
    }
    const message =
      pollError instanceof Error ? pollError.message : String(pollError);
    if (isTransientTransportError(message)) {
      storeState = {
        ...storeState,
        loading: false,
        error: null,
      };
      return;
    }
    storeState = {
      ...storeState,
      loading: false,
      error: message,
    };
  } finally {
    // Clear this poll's lock when generation still owns the slot (timeout included).
    if (generation === pollGeneration) {
      polling = false;
    }
    emit();
  }
}

function stopPolling(): void {
  pollGeneration += 1;
  polling = false;
  if (pollIntervalId != null) {
    window.clearInterval(pollIntervalId);
    pollIntervalId = null;
  }
}

function startPolling(): void {
  stopPolling();
  void pollMetrics();
  pollIntervalId = window.setInterval(() => {
    void pollMetrics();
  }, currentPollIntervalMs());
}

function commitSnapshot(snapshot: MetricsSample): boolean {
  const incomingSession = snapshot.session_id;
  const sessionChanged =
    incomingSession != null &&
    storeState.sessionId != null &&
    incomingSession !== storeState.sessionId;
  const current = storeState.snapshot;
  const seqRegressed = isStaleSeq(snapshot.seq, storeState.lastSeq);
  // Same session id but counter went back after a long silence: sampler restarted.
  const regressedAfterGap =
    seqRegressed &&
    current != null &&
    snapshot.sampled_at - current.sampled_at > SEQ_REGRESSION_GAP_MS;
  const reset = sessionChanged || regressedAfterGap || storeState.resetPending;
  if (!reset && seqRegressed) {
    return false;
  }
  if (!reset && current != null && current.sampled_at > snapshot.sampled_at) {
    return false;
  }
  storeState = {
    snapshot,
    history: reset
      ? appendHistoryOnReset(snapshot)
      : appendHistory(snapshot),
    loading: false,
    error: null,
    sessionId: incomingSession ?? storeState.sessionId,
    lastSeq: reset ? (snapshot.seq ?? null) : (snapshot.seq ?? storeState.lastSeq),
    resetPending: false,
  };
  return true;
}

function appendHistoryOnReset(snapshot: RuntimeMetricsSnapshot): MetricsHistoryPoint[] {
  return [
    {
      ping_ms: snapshot.ping_ms ?? null,
      rx_bps: snapshot.rx_bps ?? null,
      tx_bps: snapshot.tx_bps ?? null,
      sampled_at: snapshot.sampled_at,
    },
  ];
}

function applySnapshot(snapshot: MetricsSample): void {
  if (!commitSnapshot(snapshot)) {
    return;
  }
  emit();
}

function stopMobilePush(): void {
  mobilePushGeneration += 1;
  mobilePushUnlisten?.();
  mobilePushUnlisten = null;
  mobilePushActive = false;
  mobilePushStarting = false;
  mobileFallbackActive = false;
}

/** Forget the previous sampler session so the next stream starts a fresh ordering. */
function clearStreamSession(): void {
  storeState = { ...storeState, sessionId: null, lastSeq: null, resetPending: true };
}

let historyUnavailableWarned = false;

/** Seed from the plugin ring; drops the result when the push generation moved on. */
async function seedMobileMetrics(generation: number): Promise<void> {
  try {
    const samples = await api.getAndroidVpnMetricsHistory();
    if (generation !== mobilePushGeneration) {
      return;
    }
    for (const sample of samples) {
      commitSnapshot(sample);
    }
    emit();
    return;
  } catch (error) {
    if (generation !== mobilePushGeneration) {
      return;
    }
    if (!historyUnavailableWarned) {
      historyUnavailableWarned = true;
      console.warn("[fracture] android vpn metrics history unavailable", error);
    }
  }
  try {
    const snapshot = await api.getAndroidVpnMetrics();
    if (generation !== mobilePushGeneration) {
      return;
    }
    applySnapshot(snapshot);
  } catch {
    // Seed is best-effort; push remains the live path.
  }
}

async function startMobilePush(): Promise<void> {
  if (mobilePushActive || mobilePushStarting) {
    return;
  }
  mobilePushStarting = true;
  const generation = mobilePushGeneration;
  try {
    await seedMobileMetrics(generation);
    if (generation !== mobilePushGeneration) {
      return;
    }
    const unlisten = await api.onAndroidVpnMetrics((sample) => {
      applySnapshot(sample);
    });
    if (generation !== mobilePushGeneration) {
      // Stopped (or restarted) while registering: drop this late listener.
      unlisten();
      return;
    }
    mobilePushUnlisten = unlisten;
    mobilePushActive = true;
    stopPolling();
  } catch (error) {
    if (generation !== mobilePushGeneration) {
      return;
    }
    console.warn("[fracture] android vpn metrics listener failed", error);
    mobilePushActive = false;
    if (activePlatform() === "mobile") {
      mobileFallbackActive = true;
      foregroundPollMs = MOBILE_PUSH_FALLBACK_POLL_MS;
      backgroundPollMs = MOBILE_PUSH_FALLBACK_POLL_MS;
      startPolling();
    }
  } finally {
    if (generation === mobilePushGeneration) {
      mobilePushStarting = false;
    }
  }
}

function reconcilePolling(): void {
  if (!shouldPoll()) {
    stopPolling();
    stopMobilePush();
    clearStreamSession();
    storeState = { ...storeState, loading: false };
    emit();
    return;
  }
  if (activePlatform() === "mobile") {
    void startMobilePush();
    return;
  }
  stopMobilePush();
  startPolling();
}

/** Clear stuck poll lock and re-fetch immediately when subscribers are active. */
export function resetMetricsStream(): void {
  polling = false;
  pollGeneration += 1;
  stopMobilePush();
  if (shouldPoll()) {
    if (activePlatform() === "mobile") {
      void startMobilePush();
      return;
    }
    void pollMetrics();
  }
}

/** Test helper — exposes module polling flag (falsifies sticky deadlock). */
export function __isMetricsStreamPollingForTests(): boolean {
  return polling;
}

/** Test helper — isolate module store between cases. */
export function __resetMetricsStoreForTests(): void {
  historyUnavailableWarned = false;
  storeState = {
    snapshot: null,
    history: [],
    loading: false,
    error: null,
    sessionId: null,
    lastSeq: null,
    resetPending: false,
  };
  emit();
}

subscribeAppForeground(() => {
  if (!shouldPoll() || mobilePushActive) {
    return;
  }
  startPolling();
});

export interface UseMetricsStreamOptions {
  platform: "desktop" | "mobile";
  connected: boolean;
  pollIntervalMs?: number;
  backgroundPollIntervalMs?: number;
  enabled?: boolean;
}

export function useMetricsStream({
  platform,
  connected,
  pollIntervalMs = DEFAULT_POLL_MS,
  backgroundPollIntervalMs = BACKGROUND_POLL_MS,
  enabled = true,
}: UseMetricsStreamOptions) {
  const subscriberId = useRef(Symbol("metrics-subscriber"));

  useEffect(() => {
    if (!mobileFallbackActive) {
      foregroundPollMs = pollIntervalMs;
      backgroundPollMs = backgroundPollIntervalMs;
    }
    if (shouldPoll() && !mobilePushActive && !mobilePushStarting) {
      startPolling();
    }
  }, [pollIntervalMs, backgroundPollIntervalMs]);

  useEffect(() => {
    subscribers.set(subscriberId.current, {
      platform,
      connected: enabled && connected,
    });
    reconcilePolling();
    return () => {
      subscribers.delete(subscriberId.current);
      reconcilePolling();
    };
  }, [platform, connected, enabled]);

  const { snapshot, history, loading, error } = useSyncExternalStore(
    subscribeStore,
    getStoreSnapshot,
    getStoreSnapshot,
  );

  const freshness = deriveMetricFreshness(
    snapshot,
    enabled && connected,
    loading,
  );

  const refresh = useCallback(async () => {
    storeState = { ...storeState, loading: true };
    emit();
    await pollMetrics();
  }, []);

  return {
    snapshot,
    history,
    freshness,
    loading,
    error,
    refresh,
  };
}
