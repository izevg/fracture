import type { OnboardingPersistence, OnboardingReadiness } from "@/types";

import {
  deriveDesktopOnboarding,
  deriveMobileOnboarding,
  deriveOnboardingCompletionMilestone,
  resolveBootstrapWizardOpen,
  shouldAutoOpenWizard,
  shouldSilentCompleteOnboarding,
} from "@/features/onboarding/state/readiness";

import {
  isWizardStepId,
  WIZARD_STEP_IDS,
  type WizardStepId,
} from "@/features/onboarding/steps";

export {
  deriveDesktopOnboarding,
  deriveMobileOnboarding,
  deriveOnboardingCompletionMilestone,
  resolveBootstrapWizardOpen,
  shouldAutoOpenWizard,
  shouldSilentCompleteOnboarding,
};

export { isWizardStepId, WIZARD_STEP_IDS, type WizardStepId };

const PERMISSIONS_STEP_INDEX = WIZARD_STEP_IDS.indexOf("permissions");

/**
 * Step to show when the wizard is shown. A service that is not ready
 * (unreachable, not enabled, needs approval, outdated) pulls any step past
 * "permissions" back to it; earlier steps and a ready service keep `current`.
 */
export function resolveOpenStep(
  current: WizardStepId,
  readiness: OnboardingReadiness,
): WizardStepId {
  if (
    !readiness.permissions_ready &&
    WIZARD_STEP_IDS.indexOf(current) > PERMISSIONS_STEP_INDEX
  ) {
    return "permissions";
  }
  return current;
}

/** First view step after sources load. Never skips ahead from readiness. */
export function initialStepFor(
  persisted: OnboardingPersistence,
  readiness: OnboardingReadiness,
): WizardStepId {
  if (isWizardStepId(persisted.wizard_step)) {
    return resolveOpenStep(persisted.wizard_step, readiness);
  }
  return "welcome";
}

export function canAdvance(
  step: WizardStepId,
  readiness: OnboardingReadiness,
): boolean {
  switch (step) {
    case "welcome":
      return true;
    case "permissions":
      return readiness.permissions_ready;
    case "subscription":
      return readiness.has_subscription;
    case "profile":
      return readiness.has_supported_profile;
    case "connect":
      return false;
    default:
      return false;
  }
}

/** Forward jump is allowed only when every prior step can advance. */
export function canNavigateTo(
  target: WizardStepId,
  readiness: OnboardingReadiness,
): boolean {
  const targetIndex = WIZARD_STEP_IDS.indexOf(target);
  for (let index = 0; index < targetIndex; index += 1) {
    if (!canAdvance(WIZARD_STEP_IDS[index], readiness)) {
      return false;
    }
  }
  return true;
}

export function shouldOpenWizardForTimeout(input: {
  completedAt?: string | null;
  timeout: boolean;
}): boolean {
  if (input.timeout && input.completedAt) {
    return false;
  }
  return true;
}
