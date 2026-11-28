export type BackScreenId =
  | "connection"
  | "subscriptions"
  | "routing"
  | "advanced"
  | "setup-wizard"
  | (string & {});

export type BackAction =
  | "close-sheet"
  | "wizard-back"
  | "go-connection"
  | "unhandled";

export type FractureBackResult = "handled" | "unhandled";

const SECONDARY_SCREENS = new Set<string>([
  "advanced",
  "subscriptions",
  "routing",
]);

/**
 * Pure Android hardware-Back resolution.
 * Priority: open sheet → wizard (FE-01 BACK) → secondary screens → unhandled.
 */
export function resolveBack(input: {
  screen: BackScreenId;
  wizardOpen: boolean;
  sheetOpen: boolean;
}): BackAction {
  if (input.sheetOpen) {
    return "close-sheet";
  }
  if (input.wizardOpen || input.screen === "setup-wizard") {
    return "wizard-back";
  }
  if (SECONDARY_SCREENS.has(input.screen)) {
    return "go-connection";
  }
  return "unhandled";
}

const sheetClosers: Array<() => void> = [];

/** Profile (and future) sheets register a closer while open. */
export function registerSheetCloser(close: () => void): () => void {
  sheetClosers.push(close);
  return () => {
    const index = sheetClosers.lastIndexOf(close);
    if (index >= 0) {
      sheetClosers.splice(index, 1);
    }
  };
}

export function hasOpenSheet(): boolean {
  return sheetClosers.length > 0;
}

/**
 * Asks only the top-most registered sheet to close (LIFO, one Back press).
 * The registration is NOT popped here: `useBackStackSheet` cleanup removes it
 * once the sheet really closed, so a sheet that stays open keeps its entry.
 */
export function closeOpenSheets(): void {
  sheetClosers[sheetClosers.length - 1]?.();
}

type WizardBackHandler = () => FractureBackResult;

let wizardBackHandler: WizardBackHandler | null = null;

/**
 * FE-01 registers the onboarding machine BACK here.
 * Until then, callers treat `"unhandled"` as close-at-welcome.
 */
export function registerWizardBackHandler(
  handler: WizardBackHandler | null,
): () => void {
  wizardBackHandler = handler;
  return () => {
    if (wizardBackHandler === handler) {
      wizardBackHandler = null;
    }
  };
}

export function runWizardBack(): FractureBackResult {
  if (wizardBackHandler) {
    return wizardBackHandler();
  }
  return "unhandled";
}
