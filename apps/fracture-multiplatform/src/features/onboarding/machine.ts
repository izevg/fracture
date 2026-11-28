import type { OnboardingPersistence, OnboardingReadiness } from "@/types";

import {
  canAdvance,
  canNavigateTo,
  initialStepFor,
  resolveOpenStep,
} from "@/features/onboarding/state/selectors";
import {
  isWizardStepId,
  WIZARD_STEP_IDS,
  wizardStepIndex,
  type WizardStepId,
} from "./steps";

export { isWizardStepId, WIZARD_STEP_IDS, wizardStepIndex, type WizardStepId };

export type BootstrapStatus = "loading" | "ready" | "failed";

export type BootstrapCause = "timeout" | "error" | null;

export interface OnboardingState {
  bootstrap: BootstrapStatus;
  bootstrapCause: BootstrapCause;
  viewStep: WizardStepId;
  persisted: OnboardingPersistence;
  wizardOpen: boolean;
  hydrated: boolean;
  persistDirty: boolean;
}

export type OnboardingEvent =
  | {
      type: "SOURCES_LOADED";
      persisted: OnboardingPersistence;
      readiness: OnboardingReadiness;
      openWizard: boolean;
    }
  | { type: "PERSISTENCE_HINT"; persisted: OnboardingPersistence }
  | { type: "BOOTSTRAP_TIMEOUT" }
  | { type: "RETRY" }
  | { type: "NEXT"; readiness: OnboardingReadiness }
  | { type: "BACK" }
  | { type: "GOTO"; step: WizardStepId; readiness: OnboardingReadiness }
  | { type: "PERMISSION_RESULT"; granted: boolean }
  | { type: "CONNECTED"; at: string }
  | { type: "RESUMED" }
  | { type: "DISMISS"; at: string }
  | { type: "COMPLETE"; at: string }
  | { type: "CLOSE" }
  | { type: "OPEN"; readiness: OnboardingReadiness }
  | { type: "REOPEN"; readiness: OnboardingReadiness }
  | { type: "LOAD_FAILED" }
  | { type: "PATCH_PERSISTED"; patch: Partial<OnboardingPersistence> };

export const INITIAL_ONBOARDING_STATE: OnboardingState = {
  bootstrap: "loading",
  bootstrapCause: null,
  viewStep: "welcome",
  persisted: {},
  wizardOpen: false,
  hydrated: false,
  persistDirty: false,
};

export function stepAt(index: number): WizardStepId {
  const clamped = Math.max(0, Math.min(WIZARD_STEP_IDS.length - 1, index));
  return WIZARD_STEP_IDS[clamped];
}

function withWizardStep(
  persisted: OnboardingPersistence,
  step: WizardStepId,
): OnboardingPersistence {
  if (persisted.wizard_step === step) {
    return persisted;
  }
  return { ...persisted, wizard_step: step };
}

function completePersistence(
  persisted: OnboardingPersistence,
  at: string,
): OnboardingPersistence {
  if (persisted.completed_at) {
    return persisted;
  }
  return {
    ...persisted,
    completed_at: at,
    wizard_step: null,
  };
}

export function reduceOnboarding(
  state: OnboardingState,
  event: OnboardingEvent,
): OnboardingState {
  switch (event.type) {
    case "PERSISTENCE_HINT": {
      if (state.hydrated) {
        return state;
      }
      return {
        ...state,
        persisted: event.persisted,
        persistDirty: false,
      };
    }

    case "SOURCES_LOADED": {
      const persisted = event.persisted;
      if (state.hydrated) {
        return {
          ...state,
          bootstrap: "ready",
          bootstrapCause: null,
          persisted,
          wizardOpen: persisted.completed_at ? false : state.wizardOpen,
          persistDirty: false,
        };
      }
      return {
        ...state,
        bootstrap: "ready",
        bootstrapCause: null,
        viewStep: initialStepFor(persisted, event.readiness),
        persisted,
        wizardOpen: event.openWizard,
        hydrated: true,
        persistDirty: false,
      };
    }

    case "BOOTSTRAP_TIMEOUT": {
      if (state.bootstrap === "ready") {
        return state;
      }
      const completed = Boolean(state.persisted.completed_at);
      return {
        ...state,
        bootstrap: "failed",
        bootstrapCause: "timeout",
        wizardOpen: completed ? false : true,
        persistDirty: false,
      };
    }

    case "RETRY": {
      return {
        ...state,
        bootstrap: "loading",
        bootstrapCause: null,
        persistDirty: false,
      };
    }

    case "LOAD_FAILED": {
      if (state.bootstrap === "ready") {
        return state;
      }
      return {
        ...state,
        bootstrap: "failed",
        bootstrapCause: "error",
        wizardOpen: true,
        persistDirty: false,
      };
    }

    case "NEXT": {
      if (!canAdvance(state.viewStep, event.readiness)) {
        return state;
      }
      const index = wizardStepIndex(state.viewStep);
      if (index >= WIZARD_STEP_IDS.length - 1) {
        return state;
      }
      const viewStep = stepAt(index + 1);
      return {
        ...state,
        viewStep,
        persisted: withWizardStep(state.persisted, viewStep),
        persistDirty: true,
      };
    }

    case "BACK": {
      const index = wizardStepIndex(state.viewStep);
      if (index <= 0) {
        return state;
      }
      const viewStep = stepAt(index - 1);
      return {
        ...state,
        viewStep,
        persisted: withWizardStep(state.persisted, viewStep),
        persistDirty: true,
      };
    }

    case "GOTO": {
      const backward = wizardStepIndex(event.step) <= wizardStepIndex(state.viewStep);
      if (!backward && !canNavigateTo(event.step, event.readiness)) {
        return state;
      }
      if (event.step === state.viewStep) {
        return state;
      }
      return {
        ...state,
        viewStep: event.step,
        persisted: withWizardStep(state.persisted, event.step),
        persistDirty: true,
      };
    }

    case "PERMISSION_RESULT":
    case "RESUMED": {
      return state;
    }

    case "CONNECTED": {
      if (!state.wizardOpen || state.viewStep !== "connect") {
        return state;
      }
      if (state.persisted.completed_at) {
        return state;
      }
      return {
        ...state,
        wizardOpen: false,
        persisted: completePersistence(state.persisted, event.at),
        persistDirty: true,
      };
    }

    case "DISMISS": {
      return {
        ...state,
        wizardOpen: false,
        persisted: { ...state.persisted, dismissed_at: event.at },
        persistDirty: true,
      };
    }

    case "COMPLETE": {
      if (state.persisted.completed_at) {
        return { ...state, wizardOpen: false, persistDirty: false };
      }
      return {
        ...state,
        wizardOpen: false,
        persisted: completePersistence(state.persisted, event.at),
        persistDirty: true,
      };
    }

    case "CLOSE": {
      if (!state.wizardOpen) {
        return state;
      }
      return { ...state, wizardOpen: false, persistDirty: false };
    }

    case "OPEN":
    case "REOPEN": {
      return {
        ...state,
        viewStep: resolveOpenStep(state.viewStep, event.readiness),
        wizardOpen: true,
        persistDirty: false,
      };
    }

    case "PATCH_PERSISTED": {
      const keys = Object.keys(event.patch) as (keyof OnboardingPersistence)[];
      const unchanged = keys.every(
        (key) => state.persisted[key] === event.patch[key],
      );
      if (unchanged) {
        return state;
      }
      const next = { ...state.persisted, ...event.patch };
      return {
        ...state,
        persisted: next,
        persistDirty: true,
      };
    }

    default: {
      return state;
    }
  }
}

export function onboardingReducer(
  state: OnboardingState,
  event: OnboardingEvent,
): OnboardingState {
  return reduceOnboarding(state, event);
}
