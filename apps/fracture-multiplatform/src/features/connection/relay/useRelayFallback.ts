import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { toast } from "sonner";

import type { ConnectionPhase } from "@/shared/connection/phase";
import { parseIpcErrorKind } from "@/shared/copy/errorCopy";
import { getAllowRelayFallback, setAllowRelayFallback } from "@/shared/ipc/tauri";

interface RelayAttempt {
  sequence: number;
  allowRelayFallback: boolean;
}

function isRetryPhase(phase: ConnectionPhase): boolean {
  return phase === "idle" || phase === "error";
}

export function useRelayFallback(scope: object, phase: ConnectionPhase) {
  const [preference, setPreference] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [offer, setOffer] = useState<RelayAttempt | null>(null);
  const consent = useRef(false);
  const pending = useRef(false);
  const sequence = useRef(0);
  const latest = useRef({ scope, phase });
  const active = useRef(false);

  const dismiss = useCallback(() => {
    sequence.current += 1;
    setOffer(null);
  }, []);

  useLayoutEffect(() => {
    if (
      latest.current.scope !== scope ||
      phase === "connected" ||
      phase === "reconnecting" ||
      phase === "disconnecting" ||
      phase === "blocked"
    ) {
      dismiss();
    }
    latest.current = { scope, phase };
  }, [dismiss, phase, scope]);

  useEffect(() => {
    let cancelled = false;
    active.current = true;
    void (async () => {
      try {
        const enabled = (await getAllowRelayFallback()) === true;
        if (!cancelled) {
          consent.current = enabled;
          setPreference(enabled);
        }
      } catch (error) {
        console.warn("[fracture] relay fallback preference load failed", error);
      }
    })();
    return () => {
      cancelled = true;
      active.current = false;
    };
  }, []);

  useEffect(() => {
    const network: unknown = "connection" in navigator ? navigator.connection : null;
    const connection = network instanceof EventTarget ? network : null;
    window.addEventListener("online", dismiss);
    window.addEventListener("offline", dismiss);
    connection?.addEventListener("change", dismiss);
    return () => {
      window.removeEventListener("online", dismiss);
      window.removeEventListener("offline", dismiss);
      connection?.removeEventListener("change", dismiss);
    };
  }, [dismiss]);

  const beginAttempt = (): RelayAttempt | null => {
    if (pending.current) return null;
    dismiss();
    return {
      sequence: sequence.current,
      allowRelayFallback: consent.current,
    };
  };

  const reportFailure = (attempt: RelayAttempt, error: unknown) => {
    if (
      !active.current ||
      attempt.allowRelayFallback ||
      consent.current ||
      sequence.current !== attempt.sequence
    ) {
      return;
    }
    const kind = parseIpcErrorKind(error);
    if (kind === "egress_unreachable" || kind === "connect_probe_exhausted") {
      setOffer(attempt);
    }
  };

  const persist = async (enabled: boolean): Promise<boolean> => {
    if (preference === null || pending.current) {
      return false;
    }
    pending.current = true;
    setSaving(true);
    try {
      await setAllowRelayFallback(enabled);
      consent.current = enabled;
      if (active.current) setPreference(enabled);
      return true;
    } catch (error) {
      console.warn("[fracture] relay fallback preference save failed", error);
      toast.error("Не удалось сохранить настройку обхода блокировок");
      return false;
    } finally {
      pending.current = false;
      if (active.current) setSaving(false);
    }
  };

  const showOffer = preference === false && offer != null && isRetryPhase(phase);

  const setEnabled = async (enabled: boolean) => {
    if (await persist(enabled) && active.current) dismiss();
  };

  const retry = async (start: () => Promise<void>) => {
    if (
      !showOffer ||
      offer == null ||
      sequence.current !== offer.sequence ||
      !isRetryPhase(latest.current.phase)
    ) {
      return;
    }
    if (
      await persist(true) &&
      active.current &&
      sequence.current === offer.sequence &&
      isRetryPhase(latest.current.phase)
    ) {
      await start();
    }
  };

  return {
    enabled: preference === true,
    ready: preference !== null,
    saving,
    showOffer,
    setEnabled,
    retry,
    dismiss,
    beginAttempt,
    reportFailure,
  };
}
