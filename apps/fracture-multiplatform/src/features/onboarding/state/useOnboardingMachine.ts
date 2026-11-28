import { useCallback, useEffect, useMemo, useRef, useReducer } from "react";

import {
  INITIAL_ONBOARDING_STATE,
  onboardingReducer,
  type OnboardingEvent,
  type WizardStepId,
} from "@/features/onboarding/machine";
import { mergeOnboardingPersistence } from "@/features/onboarding/merge";
import { createPersistQueue } from "@/features/onboarding/state/persistQueue";
import {
  canAdvance as canAdvanceStep,
  deriveOnboardingCompletionMilestone,
  resolveBootstrapWizardOpen,
  shouldSilentCompleteOnboarding,
} from "@/features/onboarding/state/selectors";
import { ONBOARDING_BOOTSTRAP_TIMEOUT_MS } from "@/features/onboarding/state/readiness";
import type { OnboardingPersistence, OnboardingReadiness } from "@/types";

export const BOOTSTRAP_TIMEOUT_MESSAGE =
  "Не удалось загрузить состояние приложения за 8 с.";

export interface OnboardingAdapter {
  loadSources: () => Promise<OnboardingPersistence>;
  save: (next: OnboardingPersistence) => Promise<void>;
  platform: "desktop" | "mobile";
  reloadSources?: () => Promise<void>;
}

export interface UseOnboardingMachineOptions extends OnboardingAdapter {
  sourcesReady: boolean;
  deriveReadiness: (persisted: OnboardingPersistence) => OnboardingReadiness;
  connected: boolean;
}

export function resolveVisibleWizardScreen<S extends string>(
  uiScreen: S,
  wizardOpen: boolean,
  wizardScreen: S,
  navigationExplicit = false,
  bootstrapFailed = false,
): S {
  if (navigationExplicit) {
    return uiScreen;
  }
  return wizardOpen || bootstrapFailed ? wizardScreen : uiScreen;
}

export function useOnboardingMachine(options: UseOnboardingMachineOptions) {
  const { loadSources, save, sourcesReady, deriveReadiness, connected, reloadSources } =
    options;

  const [state, rawDispatch] = useReducer(
    onboardingReducer,
    INITIAL_ONBOARDING_STATE,
  );

  const readiness = useMemo(
    () => deriveReadiness(state.persisted),
    [deriveReadiness, state.persisted],
  );
  const readinessRef = useRef(readiness);
  readinessRef.current = readiness;
  const deriveReadinessRef = useRef(deriveReadiness);
  deriveReadinessRef.current = deriveReadiness;
  const stateRef = useRef(state);
  stateRef.current = state;
  const loadSourcesRef = useRef(loadSources);
  loadSourcesRef.current = loadSources;
  const reloadSourcesRef = useRef(reloadSources);
  reloadSourcesRef.current = reloadSources;
  const loadedPersistedRef = useRef<OnboardingPersistence | null>(null);
  const retryingRef = useRef(false);
  /** Generation token: results from superseded loads are ignored. */
  const loadGenRef = useRef(0);
  const sourcesReadyRef = useRef(sourcesReady);
  sourcesReadyRef.current = sourcesReady;

  const dispatchSourcesLoaded = (persisted: OnboardingPersistence) => {
    const currentReadiness = deriveReadinessRef.current(persisted);
    rawDispatch({
      type: "SOURCES_LOADED",
      persisted,
      readiness: currentReadiness,
      openWizard: resolveBootstrapWizardOpen({
        milestone: deriveOnboardingCompletionMilestone(currentReadiness),
        dismissedAt: persisted.dismissed_at,
        bootstrapError: null,
        timeout: false,
        readiness: currentReadiness,
        persistence: persisted,
      }),
    });
  };

  const queueRef = useRef<ReturnType<typeof createPersistQueue<OnboardingPersistence>> | null>(
    null,
  );
  if (queueRef.current === null) {
    queueRef.current = createPersistQueue<OnboardingPersistence>(save);
  }
  useEffect(() => {
    queueRef.current?.setSave(save);
  }, [save]);

  useEffect(() => {
    const queue = queueRef.current;
    const onPageHide = () => {
      void queue?.flush();
    };
    const onVisibility = () => {
      if (document.visibilityState === "hidden") {
        void queue?.flush();
      }
    };
    window.addEventListener("pagehide", onPageHide);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("pagehide", onPageHide);
      document.removeEventListener("visibilitychange", onVisibility);
      queue?.dispose();
    };
  }, []);

  useEffect(() => {
    if (!state.hydrated || !state.persistDirty) {
      return;
    }
    const snapshot = state.persisted;
    queueRef.current?.enqueue((prev) => mergeOnboardingPersistence(prev, snapshot));
  }, [state.persistDirty, state.persisted, state.hydrated]);

  useEffect(() => {
    let cancelled = false;
    loadGenRef.current += 1;
    // A fresh load supersedes any retry still in flight; that retry's finally
    // will see a newer generation and leave the flag alone, so clear it here.
    retryingRef.current = false;
    const generation = loadGenRef.current;
    const superseded = () => cancelled || loadGenRef.current !== generation;
    void loadSourcesRef.current().then(
      (persisted) => {
        if (superseded()) {
          return;
        }
        loadedPersistedRef.current = persisted;
        rawDispatch({ type: "PERSISTENCE_HINT", persisted });
        if (sourcesReadyRef.current && !retryingRef.current) {
          dispatchSourcesLoaded(persisted);
        }
      },
      (error: unknown) => {
        console.warn("[fracture] onboarding loadSources failed", error);
        if (!superseded()) {
          rawDispatch({ type: "LOAD_FAILED" });
        }
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (state.bootstrap !== "loading") {
      return;
    }
    const timer = window.setTimeout(() => {
      rawDispatch({ type: "BOOTSTRAP_TIMEOUT" });
    }, ONBOARDING_BOOTSTRAP_TIMEOUT_MS);
    return () => {
      window.clearTimeout(timer);
    };
  }, [state.bootstrap]);

  useEffect(() => {
    if (!sourcesReady || state.bootstrap === "ready" || retryingRef.current) {
      return;
    }
    const persisted = loadedPersistedRef.current;
    if (persisted == null) {
      return;
    }
    dispatchSourcesLoaded(persisted);
  }, [sourcesReady, state.bootstrap, state.bootstrapCause]);

  useEffect(() => {
    if (state.wizardOpen) {
      return;
    }
    if (state.bootstrap !== "ready") {
      return;
    }
    const persisted = state.persisted;
    if (
      !shouldSilentCompleteOnboarding({
        allSourcesLoaded: sourcesReady,
        bootstrapError: null,
        milestone: deriveOnboardingCompletionMilestone(readiness),
        completedAt: persisted.completed_at,
        dismissedAt: persisted.dismissed_at,
      })
    ) {
      return;
    }
    rawDispatch({ type: "COMPLETE", at: new Date().toISOString() });
  }, [
    connected,
    readiness,
    sourcesReady,
    state.bootstrap,
    state.persisted,
    state.wizardOpen,
  ]);

  useEffect(() => {
    if (!connected) {
      return;
    }
    rawDispatch({ type: "CONNECTED", at: new Date().toISOString() });
  }, [connected]);

  const dispatch = useCallback((event: OnboardingEvent) => {
    rawDispatch(event);
  }, []);

  const next = useCallback(() => {
    rawDispatch({ type: "NEXT", readiness: readinessRef.current });
  }, []);

  const back = useCallback(() => {
    rawDispatch({ type: "BACK" });
  }, []);

  const goto = useCallback((step: WizardStepId) => {
    rawDispatch({ type: "GOTO", step, readiness: readinessRef.current });
  }, []);

  const skip = useCallback(() => {
    rawDispatch({ type: "DISMISS", at: new Date().toISOString() });
  }, []);

  const dismiss = useCallback(() => {
    rawDispatch({ type: "DISMISS", at: new Date().toISOString() });
  }, []);

  const complete = useCallback(() => {
    rawDispatch({ type: "COMPLETE", at: new Date().toISOString() });
  }, []);

  const retry = useCallback(async () => {
    retryingRef.current = true;
    loadGenRef.current += 1;
    const generation = loadGenRef.current;
    loadedPersistedRef.current = null;
    rawDispatch({ type: "RETRY" });
    try {
      await reloadSourcesRef.current?.();
      const persisted = await loadSourcesRef.current();
      if (loadGenRef.current !== generation) {
        return;
      }
      loadedPersistedRef.current = persisted;
      dispatchSourcesLoaded(persisted);
    } catch (error: unknown) {
      if (loadGenRef.current !== generation) {
        return;
      }
      console.warn("[fracture] onboarding retry failed", error);
      rawDispatch({ type: "LOAD_FAILED" });
    } finally {
      if (loadGenRef.current === generation) {
        retryingRef.current = false;
      }
    }
  }, []);

  const reopen = useCallback(() => {
    rawDispatch({ type: "OPEN", readiness: readinessRef.current });
  }, []);

  const close = useCallback(() => {
    rawDispatch({ type: "CLOSE" });
  }, []);

  const persistDraft = useCallback((patch: Partial<OnboardingPersistence>) => {
    rawDispatch({ type: "PATCH_PERSISTED", patch });
  }, []);

  const canAdvanceCurrent = canAdvanceStep(state.viewStep, readiness);

  const bootstrapError =
    state.bootstrap === "failed" ? BOOTSTRAP_TIMEOUT_MESSAGE : null;

  const shouldShowOnboardingWizard = state.wizardOpen;

  return {
    state,
    dispatch,
    canAdvance: canAdvanceCurrent,
    bootstrapError,
    shouldShowOnboardingWizard,
    persistDraft,
    next,
    back,
    goto,
    skip,
    dismiss,
    complete,
    retry,
    reopen,
    close,
  };
}

export type UseOnboardingMachineReturn = ReturnType<typeof useOnboardingMachine>;
