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
/** Matches Rust `STALE_AFTER_MS` and Android `VpnMetricsStore.STALE_AFTER_MS`. */
export const METRICS_STALE_AFTER_MS = 15_000;
const FRESHNESS_TICK_MS = 3_000;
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
  session_id?: string | null;
  seq?: number | null;
};

interface MetricsStoreState {
  snapshot: RuntimeMetricsSnapshot | null;
  history: MetricsHistoryPoint[];
  loading: boolean;
  error: string | null;
  sessionId: string | null;
  lastSeq: number | null;
  /** Context key (profile + mode) so switching servers resets chart history cleanly. */
  contextKey: string | null;
  /** Monotonic receipt timestamp (ms) for client-side push staleness detection. */
  lastReceivedMonoMs: number | null;
  /** Stream was explicitly disconnected: next sample starts a fresh history. */
  resetPending: boolean;
}

interface MetricsSubscriber {
  platform: "desktop" | "mobile";
  connected: boolean;
  sessionKey?: string;
}

let storeState: MetricsStoreState = {
  snapshot: null,
  history: [],
  loading: false,
  error: null,
  sessionId: null,
  lastSeq: null,
  contextKey: null,
  lastReceivedMonoMs: null,
  resetPending: false,
};

const listeners = new Set<() => void>();
const subscribers = new Map<symbol, MetricsSubscriber>();

let pollIntervalId: ReturnType<typeof setInterval> | null = null;
let freshnessIntervalId: ReturnType<typeof setInterval> | null = null;
let polling = false;
let pollGeneration = 0;
let configuredForegroundPollMs = DEFAULT_POLL_MS;
let configuredBackgroundPollMs = BACKGROUND_POLL_MS;
let foregroundPollMs = DEFAULT_POLL_MS;
let backgroundPollMs = BACKGROUND_POLL_MS;
let mobilePushUnlisten: (() => void) | null = null;
let mobilePushActive = false;
let mobilePushStarting = false;
/** Bumped on every stop; a stale start must undo its own registration. */
let mobilePushGeneration = 0;
let mobileFallbackActive = false;
let desktopSeededSessionId: string | null = null;

function monoNow(): number {
  return typeof performance !== "undefined" ? performance.now() : Date.now();
}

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

function hasExplicitDisconnectedSubscriber(): boolean {
  if (subscribers.size === 0) {
    return false;
  }
  for (const subscriber of subscribers.values()) {
    if (subscriber.connected) {
      return false;
    }
  }
  return true;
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

function activeContextKey(): string | null {
  for (const subscriber of subscribers.values()) {
    if (subscriber.connected && subscriber.sessionKey) {
      return subscriber.sessionKey;
    }
  }
  return null;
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

async function seedDesktopHistory(generation: number): Promise<void> {
  if (
    storeState.history.length > 1 &&
    storeState.sessionId != null &&
    storeState.sessionId === desktopSeededSessionId
  ) {
    return;
  }
  try {
    const samples = await api.getMetricsHistory();
    if (generation !== pollGeneration || !shouldPoll()) {
      return;
    }
    let committed = false;
    for (const sample of samples) {
      if (commitSnapshot(sample)) {
        committed = true;
      }
    }
    if (committed) {
      desktopSeededSessionId = storeState.sessionId;
      emit();
    }
  } catch {
    // Older desktop services without GetMetricsHistory gracefully fall back to getMetrics().
  }
}

async function pollMetrics(): Promise<void> {
  if (!shouldPoll() || polling) {
    if (!shouldPoll() && storeState.loading) {
      storeState = { ...storeState, loading: false };
      emit();
    }
    return;
  }

  polling = true;
  const controller = new AbortController();
  const generation = pollGeneration;
  try {
    if (activePlatform() === "desktop" && storeState.history.length === 0) {
      await seedDesktopHistory(generation);
      if (controller.signal.aborted || generation !== pollGeneration) {
        return;
      }
    }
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
    if (generation === pollGeneration) {
      polling = false;
    }
    emit();
  }
}

function stopFreshnessTicker(): void {
  if (freshnessIntervalId != null) {
    window.clearInterval(freshnessIntervalId);
    freshnessIntervalId = null;
  }
}

function ensureFreshnessTicker(): void {
  if (freshnessIntervalId != null) {
    return;
  }
  freshnessIntervalId = window.setInterval(() => {
    const snap = storeState.snapshot;
    const receivedAt = storeState.lastReceivedMonoMs;
    if (!snap || snap.stale || receivedAt == null) {
      return;
    }
    if (monoNow() - receivedAt > METRICS_STALE_AFTER_MS) {
      storeState = {
        ...storeState,
        snapshot: { ...snap, stale: true },
      };
      emit();
    }
  }, FRESHNESS_TICK_MS);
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
  ensureFreshnessTicker();
  void pollMetrics();
  pollIntervalId = window.setInterval(() => {
    void pollMetrics();
  }, currentPollIntervalMs());
}

function commitSnapshot(snapshot: MetricsSample): boolean {
  // Never store OS fallback counters as live tunnel metrics or chart points.
  if (snapshot.source === "os_fallback") {
    return false;
  }
  const hasRealSample =
    snapshot.source !== "unavailable" || snapshot.ping_ms != null;
  if (!hasRealSample && snapshot.sampled_at <= 0) {
    return false;
  }

  const incomingSession = snapshot.session_id ?? undefined;
  const incomingSeq = snapshot.seq ?? undefined;
  const sessionChanged =
    incomingSession != null &&
    incomingSession !== "" &&
    storeState.sessionId != null &&
    incomingSession !== storeState.sessionId;
  const current = storeState.snapshot;
  const seqRegressed = isStaleSeq(incomingSeq, storeState.lastSeq);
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

  const nextHistory = !hasRealSample
    ? storeState.history
    : reset
      ? appendHistoryOnReset(snapshot)
      : appendHistory(snapshot);

  storeState = {
    ...storeState,
    snapshot,
    history: nextHistory,
    loading: false,
    error: null,
    sessionId: incomingSession ?? (reset ? null : storeState.sessionId),
    lastSeq: reset
      ? (incomingSeq ?? null)
      : (incomingSeq ?? storeState.lastSeq),
    lastReceivedMonoMs: snapshot.stale ? storeState.lastReceivedMonoMs : monoNow(),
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
  if (mobileFallbackActive) {
    mobileFallbackActive = false;
    foregroundPollMs = configuredForegroundPollMs;
    backgroundPollMs = configuredBackgroundPollMs;
  }
}

/**
 * Clears all session metrics immediately on disconnect/context change so stale
 * numbers and sparklines from a previous session never stay on screen.
 */
function clearStreamData(): void {
  desktopSeededSessionId = null;
  storeState = {
    snapshot: null,
    history: [],
    loading: false,
    error: null,
    sessionId: null,
    lastSeq: null,
    contextKey: null,
    lastReceivedMonoMs: null,
    resetPending: false,
  };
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
  ensureFreshnessTicker();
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
    stopFreshnessTicker();
    // Only clear stored telemetry when a mounted subscriber explicitly became
    // disconnected (not when all screens briefly unmounted during tab navigation).
    if (hasExplicitDisconnectedSubscriber()) {
      clearStreamData();
    } else {
      storeState = { ...storeState, loading: false };
    }
    emit();
    return;
  }

  const nextContext = activeContextKey();
  if (
    nextContext != null &&
    storeState.contextKey != null &&
    nextContext !== storeState.contextKey
  ) {
    clearStreamData();
  }
  if (nextContext != null && nextContext !== storeState.contextKey) {
    storeState = { ...storeState, contextKey: nextContext };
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
  stopPolling();
  stopMobilePush();
  stopFreshnessTicker();
  historyUnavailableWarned = false;
  desktopSeededSessionId = null;
  configuredForegroundPollMs = DEFAULT_POLL_MS;
  configuredBackgroundPollMs = BACKGROUND_POLL_MS;
  foregroundPollMs = DEFAULT_POLL_MS;
  backgroundPollMs = BACKGROUND_POLL_MS;
  clearStreamData();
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
  /** Optional key (e.g. `${profileTag}|${mode}`) to reset history on server/mode switch. */
  sessionKey?: string;
  pollIntervalMs?: number;
  backgroundPollIntervalMs?: number;
  enabled?: boolean;
}

export function useMetricsStream({
  platform,
  connected,
  sessionKey,
  pollIntervalMs = DEFAULT_POLL_MS,
  backgroundPollIntervalMs = BACKGROUND_POLL_MS,
  enabled = true,
}: UseMetricsStreamOptions) {
  const subscriberId = useRef(Symbol("metrics-subscriber"));

  useEffect(() => {
    configuredForegroundPollMs = pollIntervalMs;
    configuredBackgroundPollMs = backgroundPollIntervalMs;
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
      sessionKey,
    });
    reconcilePolling();
    return () => {
      subscribers.delete(subscriberId.current);
      reconcilePolling();
    };
  }, [platform, connected, enabled, sessionKey]);

  const { snapshot, history, loading, error } = useSyncExternalStore(
    subscribeStore,
    getStoreSnapshot,
    getStoreSnapshot,
  );

  const active = enabled && connected;
  const visibleSnapshot = active ? snapshot : null;
  const visibleHistory = active ? history : [];
  const freshness = deriveMetricFreshness(visibleSnapshot, active, loading);

  const refresh = useCallback(async () => {
    if (!shouldPoll()) {
      storeState = { ...storeState, loading: false };
      emit();
      return;
    }
    storeState = { ...storeState, loading: true };
    emit();
    await pollMetrics();
  }, []);

  return {
    snapshot: visibleSnapshot,
    history: visibleHistory,
    freshness,
    loading,
    error,
    refresh,
  };
}
