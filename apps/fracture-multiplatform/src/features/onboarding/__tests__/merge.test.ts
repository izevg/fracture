import { describe, expect, it } from "vitest";

import { mergeOnboardingPersistence } from "@/features/onboarding/merge";

describe("mergeOnboardingPersistence", () => {
  it("never drops known timestamps when a later snapshot omits them", () => {
    const merged = mergeOnboardingPersistence(
      {
        completed_at: "2026-01-01T00:00:00Z",
        dismissed_at: "2026-01-02T00:00:00Z",
        vpn_disclosure_accepted_at: "2026-01-03T00:00:00Z",
        wizard_step: "welcome",
      },
      { wizard_step: "permissions" },
    );

    expect(merged.completed_at).toBe("2026-01-01T00:00:00Z");
    expect(merged.dismissed_at).toBe("2026-01-02T00:00:00Z");
    expect(merged.vpn_disclosure_accepted_at).toBe("2026-01-03T00:00:00Z");
    expect(merged.wizard_step).toBe("permissions");
  });

  it("keeps an explicit newer timestamp", () => {
    const merged = mergeOnboardingPersistence(
      { completed_at: "2026-01-01T00:00:00Z" },
      { completed_at: "2026-02-01T00:00:00Z" },
    );
    expect(merged.completed_at).toBe("2026-02-01T00:00:00Z");
  });
});
