import { useCallback, useRef, useState } from "react";

import {
  mergePhaseOverlay,
  togglePolicy,
  type ConnectionPhase,
  type ToggleIntent,
  type TogglePolicy,
} from "@/shared/connection/phase";

export type PhaseOverlay = Extract<
  ConnectionPhase,
  "preparing" | "connecting" | "disconnecting"
> | null;

/** Passed to start/stop so post-await side effects can skip once superseded. */
export interface ConnectionActionContext {
  /** False once a newer toggle (e.g. Stop during start) has taken over. */
  isCurrent: () => boolean;
}

export interface UseConnectionControllerOptions {
  phase: ConnectionPhase;
  proxyEnabled?: boolean;
  start: (ctx: ConnectionActionContext) => Promise<void>;
  stop: (ctx: ConnectionActionContext) => Promise<void>;
  onError?: (err: unknown) => void;
}

export function useConnectionController({
  phase,
  proxyEnabled = false,
  start,
  stop,
  onError,
}: UseConnectionControllerOptions) {
  const [connectionBusy, setConnectionBusy] = useState(false);
  const [overlay, setOverlay] = useState<PhaseOverlay>(null);
  const generationRef = useRef(0);
  const startRef = useRef(start);
  const stopRef = useRef(stop);
  const onErrorRef = useRef(onError);
  startRef.current = start;
  stopRef.current = stop;
  onErrorRef.current = onError;

  const displayPhase = mergePhaseOverlay(phase, overlay);
  const policy: TogglePolicy = togglePolicy(displayPhase, proxyEnabled);

  const runToggle = useCallback(async (intent?: ToggleIntent) => {
    const nextPolicy = togglePolicy(
      mergePhaseOverlay(phase, overlay),
      proxyEnabled,
    );
    if (nextPolicy.disabled || (intent != null && nextPolicy.intent !== intent)) {
      return;
    }
    if (connectionBusy && nextPolicy.intent !== "stop") {
      return;
    }

    const generation = generationRef.current + 1;
    generationRef.current = generation;
    setConnectionBusy(true);
    setOverlay(nextPolicy.intent === "stop" ? "disconnecting" : "preparing");
    const ctx: ConnectionActionContext = {
      isCurrent: () => generationRef.current === generation,
    };
    try {
      if (nextPolicy.intent === "stop") {
        await stopRef.current(ctx);
      } else {
        await startRef.current(ctx);
      }
    } catch (err) {
      if (generationRef.current === generation) {
        onErrorRef.current?.(err);
      }
    } finally {
      if (generationRef.current === generation) {
        setConnectionBusy(false);
        setOverlay(null);
      }
    }
  }, [connectionBusy, overlay, phase, proxyEnabled]);

  const latestToggle = useRef(runToggle);
  latestToggle.current = runToggle;
  const toggle = useCallback(() => runToggle(), [runToggle]);
  const startIfIdle = useCallback(() => latestToggle.current("start"), []);

  /** Stop then start under one generation; only while connected-ish and idle. */
  const restart = useCallback(async (): Promise<boolean> => {
    const current = togglePolicy(
      mergePhaseOverlay(phase, overlay),
      proxyEnabled,
    );
    if (current.disabled || current.intent !== "stop" || connectionBusy) {
      return false;
    }
    const generation = generationRef.current + 1;
    generationRef.current = generation;
    setConnectionBusy(true);
    setOverlay("disconnecting");
    const ctx: ConnectionActionContext = {
      isCurrent: () => generationRef.current === generation,
    };
    let started = false;
    try {
      await stopRef.current(ctx);
      if (!ctx.isCurrent()) return false;
      setOverlay("preparing");
      started = true;
      await startRef.current(ctx);
    } catch (err) {
      if (ctx.isCurrent()) onErrorRef.current?.(err);
    } finally {
      if (ctx.isCurrent()) {
        setConnectionBusy(false);
        setOverlay(null);
      }
    }
    return started;
  }, [connectionBusy, overlay, phase, proxyEnabled]);

  return {
    restart,
    connectionBusy,
    overlay,
    displayPhase,
    policy,
    startIfIdle,
    toggle,
  };
}
