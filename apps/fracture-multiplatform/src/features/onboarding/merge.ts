import type { OnboardingPersistence } from "@/types";

const KEPT_TIMESTAMPS = [
  "completed_at",
  "dismissed_at",
  "vpn_disclosure_accepted_at",
] as const;

function hasTimestamp(value: string | null | undefined): value is string {
  return typeof value === "string" && value.length > 0;
}

/** Functional merge that never drops known onboarding timestamps. */
export function mergeOnboardingPersistence(
  previous: OnboardingPersistence | undefined,
  next: OnboardingPersistence,
): OnboardingPersistence {
  const merged: OnboardingPersistence = { ...previous, ...next };
  if (!previous) {
    return merged;
  }
  for (const key of KEPT_TIMESTAMPS) {
    if (hasTimestamp(previous[key]) && !hasTimestamp(next[key])) {
      merged[key] = previous[key];
    }
  }
  return merged;
}
