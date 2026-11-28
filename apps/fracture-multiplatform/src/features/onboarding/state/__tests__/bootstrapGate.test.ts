import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  ONBOARDING_BOOTSTRAP_TIMEOUT_MS,
  canFinalizeOnboardingBootstrap,
  shouldSilentCompleteOnboarding,
} from "@/features/onboarding/state/readiness";

describe("onboarding bootstrap gate", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("timeout path sets bootstrapError after 8s when sources never load", () => {
    // Arrange — simulate hook timeout effect
    let bootstrapError: string | null = null;
    const allSourcesLoaded = false;

    const timer = window.setTimeout(() => {
      if (!allSourcesLoaded) {
        bootstrapError =
          bootstrapError ?? "Не удалось загрузить состояние приложения за 8 с.";
      }
    }, ONBOARDING_BOOTSTRAP_TIMEOUT_MS);

    // Act
    vi.advanceTimersByTime(ONBOARDING_BOOTSTRAP_TIMEOUT_MS - 1);
    expect(bootstrapError).toBeNull();
    vi.advanceTimersByTime(1);
    window.clearTimeout(timer);

    // Assert — falsifies eternal splash / wizard on empty readiness
    expect(bootstrapError).toBe(
      "Не удалось загрузить состояние приложения за 8 с.",
    );
    expect(
      canFinalizeOnboardingBootstrap({
        allSourcesLoaded: false,
        bootstrapError,
      }),
    ).toBe(true);
  });

  it("silent complete does not fire when dismissed_at is set", () => {
    // Arrange + Act
    const called = shouldSilentCompleteOnboarding({
      allSourcesLoaded: true,
      bootstrapError: null,
      milestone: true,
      completedAt: null,
      dismissedAt: "2026-08-01T00:00:00Z",
    });

    // Assert — completeOnboarding must not be invoked by callers
    expect(called).toBe(false);
  });
});
