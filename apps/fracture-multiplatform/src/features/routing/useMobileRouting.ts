import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import * as api from "@/shared/ipc/tauri";
import { friendlyServiceError } from "@/shared/copy/emptyStates";
import { inferRuleKind, validateRuleValue } from "@/shared/validation/validation";
import type {
  AndroidRouting,
  BypassEntry,
  TransportTuningConfig,
} from "@/types";

export type RoutingRule = BypassEntry;

export interface RoutingDraft {
  whitelist: RoutingRule[];
  bypass: RoutingRule[];
  tuning: TransportTuningConfig;
}

export interface UseMobileRoutingOptions {
  /** Stop → start of the VPN; supplied by the connection owner. */
  reconnect: () => Promise<boolean>;
  /** VPN is connected/connecting/reconnecting; the reconnect banner needs this. */
  active: boolean;
}

export { inferRuleKind };

function toRules(values: string[]): RoutingRule[] {
  return values.map((value) => ({
    id: crypto.randomUUID(),
    enabled: true,
    comment: null,
    value,
    kind: inferRuleKind(value),
  }));
}

function toDraft(routing: AndroidRouting): RoutingDraft {
  return {
    whitelist: toRules(routing.whitelist),
    bypass: toRules(routing.bypass),
    tuning: routing.transport_tuning,
  };
}

function toWire(draft: RoutingDraft): AndroidRouting {
  const values = (rules: RoutingRule[]) => rules.map((r) => r.value.trim());
  return {
    whitelist: values(draft.whitelist),
    bypass: values(draft.bypass),
    transport_tuning: draft.tuning,
  };
}

function wireKey(routing: AndroidRouting): string {
  return JSON.stringify(routing);
}

/** First blocking problem in the draft, or null when it can be saved. */
export function validateDraft(draft: RoutingDraft): string | null {
  for (const [label, rules] of [
    ["Whitelist", draft.whitelist],
    ["Bypass", draft.bypass],
  ] as const) {
    const seen = new Set<string>();
    for (const rule of rules) {
      const err = validateRuleValue(rule.value, rule.kind);
      if (err) return `${label}: ${rule.value.trim() || "—"} — ${err}`;
      const key = `${rule.kind}:${rule.value.trim()}`;
      if (seen.has(key)) return `${label}: дубликат ${rule.value.trim()}`;
      seen.add(key);
    }
  }
  return null;
}

export function useMobileRouting({ reconnect, active }: UseMobileRoutingOptions) {
  const [baseline, setBaseline] = useState<AndroidRouting | null>(null);
  const [draft, setDraft] = useState<RoutingDraft | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [needsReconnect, setNeedsReconnect] = useState(false);
  const [reconnecting, setReconnecting] = useState(false);
  const reconnectRef = useRef(reconnect);
  reconnectRef.current = reconnect;

  const load = useCallback(async () => {
    try {
      const routing = await api.getAndroidRouting();
      setBaseline(routing);
      setDraft(toDraft(routing));
      setLoadError(null);
    } catch (err) {
      setLoadError(friendlyServiceError(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const dirty = useMemo(
    () =>
      baseline !== null &&
      draft !== null &&
      wireKey(toWire(draft)) !== wireKey(baseline),
    [baseline, draft],
  );

  const validationError = useMemo(
    () => (draft ? validateDraft(draft) : null),
    [draft],
  );

  const setWhitelist = useCallback((whitelist: RoutingRule[]) => {
    setDraft((prev) => (prev ? { ...prev, whitelist } : prev));
  }, []);
  const setBypass = useCallback((bypass: RoutingRule[]) => {
    setDraft((prev) => (prev ? { ...prev, bypass } : prev));
  }, []);
  const setTuning = useCallback((tuning: TransportTuningConfig) => {
    setDraft((prev) => (prev ? { ...prev, tuning } : prev));
  }, []);

  const discard = useCallback(() => {
    if (baseline) setDraft(toDraft(baseline));
    setSaveError(null);
  }, [baseline]);

  const save = useCallback(async (): Promise<boolean> => {
    if (!draft || saving || validateDraft(draft) !== null) return false;
    const wire = toWire(draft);
    setSaving(true);
    setSaveError(null);
    try {
      const result = await api.saveAndroidRouting(wire);
      setBaseline(wire);
      if (result.requires_reconnect) setNeedsReconnect(true);
      return true;
    } catch (err) {
      setSaveError(friendlyServiceError(err));
      return false;
    } finally {
      setSaving(false);
    }
  }, [draft, saving]);

  const applyAndReconnect = useCallback(async () => {
    if (!active) {
      setNeedsReconnect(false);
      return;
    }
    setReconnecting(true);
    try {
      // false = the controller declined (busy / user already disconnected): keep the banner state.
      const restarted = await reconnectRef.current();
      if (restarted) setNeedsReconnect(false);
    } catch (err) {
      setSaveError(friendlyServiceError(err));
    } finally {
      setReconnecting(false);
    }
  }, [active]);

  return {
    draft,
    loaded: draft !== null,
    loadError,
    retryLoad: load,
    dirty,
    validationError,
    saving,
    saveError,
    needsReconnect: needsReconnect && active,
    reconnecting,
    setWhitelist,
    setBypass,
    setTuning,
    save,
    discard,
    applyAndReconnect,
    dismissReconnect: () => setNeedsReconnect(false),
  };
}

export type UseMobileRoutingReturn = ReturnType<typeof useMobileRouting>;
