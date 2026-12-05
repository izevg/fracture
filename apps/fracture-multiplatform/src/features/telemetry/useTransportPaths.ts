import { useCallback, useEffect, useRef, useState } from "react";

import * as api from "@/shared/ipc/tauri";
import type { TransportPathsSnapshot } from "@/types";

export interface UseTransportPathsOptions {
  platform: "desktop" | "mobile";
  allowRelayFallback?: boolean;
  /** Re-fetches active path metadata when connection/profile state changes. */
  refreshKey?: string;
  enabled?: boolean;
}

export function useTransportPaths({
  platform,
  allowRelayFallback,
  refreshKey = "",
  enabled = true,
}: UseTransportPathsOptions) {
  const [snapshot, setSnapshot] = useState<TransportPathsSnapshot | null>(null);
  const [loading, setLoading] = useState(false);
  const [comparing, setComparing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const refresh = useCallback(async () => {
    if (!enabled) {
      return;
    }
    setLoading(true);
    try {
      const next =
        platform === "desktop"
          ? await api.getTransportPaths(allowRelayFallback)
          : await api.getAndroidTransportPaths(allowRelayFallback);
      if (!mounted.current) return;
      setSnapshot(next);
      setError(null);
    } catch (err) {
      if (!mounted.current) return;
      console.warn("[fracture] transport paths load failed", err);
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      if (mounted.current) {
        setLoading(false);
      }
    }
  }, [platform, allowRelayFallback, enabled]);

  useEffect(() => {
    void refresh();
  }, [refresh, refreshKey]);

  const compare = useCallback(async () => {
    if (!enabled || comparing) {
      return;
    }
    setComparing(true);
    setError(null);
    try {
      const next =
        platform === "desktop"
          ? await api.compareTransportPaths(allowRelayFallback)
          : await api.compareAndroidTransportPaths(allowRelayFallback);
      if (!mounted.current) return;
      setSnapshot(next);
    } catch (err) {
      if (!mounted.current) return;
      const message = err instanceof Error ? err.message : String(err);
      console.warn("[fracture] transport path comparison failed", err);
      setError(message);
    } finally {
      if (mounted.current) {
        setComparing(false);
      }
    }
  }, [platform, allowRelayFallback, enabled, comparing]);

  return {
    snapshot,
    loading,
    comparing: comparing || Boolean(snapshot?.comparing),
    error,
    refresh,
    compare,
  };
}
