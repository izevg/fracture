import type { WizardStepId } from "@/types";

export type { WizardStepId };

export const WIZARD_STEP_IDS: readonly WizardStepId[] = [
  "welcome",
  "permissions",
  "subscription",
  "profile",
  "connect",
];

export function isWizardStepId(
  value: string | null | undefined,
): value is WizardStepId {
  return (
    value != null && (WIZARD_STEP_IDS as readonly string[]).includes(value)
  );
}

export function wizardStepIndex(step: WizardStepId): number {
  return WIZARD_STEP_IDS.indexOf(step);
}
