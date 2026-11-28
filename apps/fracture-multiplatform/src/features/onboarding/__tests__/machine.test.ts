import { describe, expect, it } from "vitest";

import type { OnboardingReadiness } from "@/types";

import {
  INITIAL_ONBOARDING_STATE,
  reduceOnboarding,
  type OnboardingEvent,
  type OnboardingState,
} from "@/features/onboarding/machine";
import { initialStepFor } from "@/features/onboarding/state/selectors";

const emptyReadiness: OnboardingReadiness = {
  phase: "permissions",
  blockers: [],
  recommended: null,
  has_subscription: false,
  has_supported_profile: false,
  permissions_ready: false,
  runtime_ready: false,
};

const readyAll: OnboardingReadiness = {
  ...emptyReadiness,
  phase: "connect",
  permissions_ready: true,
  runtime_ready: true,
  has_subscription: true,
  has_supported_profile: true,
};

function apply(
  events: OnboardingEvent[],
  start: OnboardingState = INITIAL_ONBOARDING_STATE,
): OnboardingState {
  return events.reduce(reduceOnboarding, start);
}

describe("onboarding machine", () => {
  it("starts at welcome and hydrates viewStep only on SOURCES_LOADED", () => {
    const hinted = reduceOnboarding(INITIAL_ONBOARDING_STATE, {
      type: "PERSISTENCE_HINT",
      persisted: { wizard_step: "profile" },
    });
    expect(hinted.viewStep).toBe("welcome");
    expect(hinted.hydrated).toBe(false);

    const loaded = reduceOnboarding(hinted, {
      type: "SOURCES_LOADED",
      persisted: { wizard_step: "profile" },
      readiness: readyAll,
      openWizard: true,
    });
    expect(loaded.viewStep).toBe("profile");
    expect(loaded.wizardOpen).toBe(true);
    expect(loaded.bootstrap).toBe("ready");
  });

  it("initialStepFor never skips ahead from readiness", () => {
    expect(initialStepFor({}, readyAll)).toBe("welcome");
    expect(initialStepFor({ wizard_step: "subscription" }, readyAll)).toBe(
      "subscription",
    );
    // A service that is not ready pulls later persisted steps back to permissions.
    expect(initialStepFor({ wizard_step: "subscription" }, emptyReadiness)).toBe(
      "permissions",
    );
  });

  it("NEXT is blocked until the current step is ready", () => {
    const open = apply([
      {
        type: "SOURCES_LOADED",
        persisted: {},
        readiness: emptyReadiness,
        openWizard: true,
      },
    ]);
    const afterWelcome = reduceOnboarding(open, {
      type: "NEXT",
      readiness: emptyReadiness,
    });
    expect(afterWelcome.viewStep).toBe("permissions");

    const stuck = reduceOnboarding(afterWelcome, {
      type: "NEXT",
      readiness: emptyReadiness,
    });
    expect(stuck.viewStep).toBe("permissions");

    const advanced = reduceOnboarding(stuck, {
      type: "NEXT",
      readiness: { ...emptyReadiness, permissions_ready: true },
    });
    expect(advanced.viewStep).toBe("subscription");
  });

  it("BACK goes exactly one step and stays there when readiness jumps", () => {
    const onProfile = apply([
      {
        type: "SOURCES_LOADED",
        persisted: { wizard_step: "profile" },
        readiness: readyAll,
        openWizard: true,
      },
      { type: "BACK" },
    ]);
    expect(onProfile.viewStep).toBe("subscription");

    const afterReadyChange = reduceOnboarding(onProfile, {
      type: "PERMISSION_RESULT",
      granted: true,
    });
    expect(afterReadyChange.viewStep).toBe("subscription");

    const afterResume = reduceOnboarding(afterReadyChange, { type: "RESUMED" });
    expect(afterResume.viewStep).toBe("subscription");
  });

  it("readiness / RESUMED / PERMISSION_RESULT never move the view", () => {
    const open = apply([
      {
        type: "SOURCES_LOADED",
        persisted: {},
        readiness: emptyReadiness,
        openWizard: true,
      },
    ]);
    expect(open.viewStep).toBe("welcome");
    expect(
      reduceOnboarding(open, { type: "PERMISSION_RESULT", granted: true }).viewStep,
    ).toBe("welcome");
    expect(reduceOnboarding(open, { type: "RESUMED" }).viewStep).toBe("welcome");
  });

  it("timeout opens retry unless completed_at is set", () => {
    const failed = reduceOnboarding(INITIAL_ONBOARDING_STATE, {
      type: "BOOTSTRAP_TIMEOUT",
    });
    expect(failed.bootstrap).toBe("failed");
    expect(failed.wizardOpen).toBe(true);

    const completedHint = reduceOnboarding(INITIAL_ONBOARDING_STATE, {
      type: "PERSISTENCE_HINT",
      persisted: { completed_at: "2026-01-01T00:00:00Z" },
    });
    const timedOutCompleted = reduceOnboarding(completedHint, {
      type: "BOOTSTRAP_TIMEOUT",
    });
    expect(timedOutCompleted.bootstrap).toBe("failed");
    expect(timedOutCompleted.wizardOpen).toBe(false);
  });

  it("timeout → retry → late sources clear failed", () => {
    const timedOut = reduceOnboarding(INITIAL_ONBOARDING_STATE, {
      type: "BOOTSTRAP_TIMEOUT",
    });
    expect(timedOut.bootstrap).toBe("failed");

    const retrying = reduceOnboarding(timedOut, { type: "RETRY" });
    expect(retrying.bootstrap).toBe("loading");
    expect(retrying.viewStep).toBe("welcome");

    const late = reduceOnboarding(retrying, {
      type: "SOURCES_LOADED",
      persisted: {},
      readiness: emptyReadiness,
      openWizard: true,
    });
    expect(late.bootstrap).toBe("ready");
    expect(late.viewStep).toBe("welcome");
    expect(late.wizardOpen).toBe(true);
  });

  it("late sources after hydrate keep the current viewStep", () => {
    const onPermissions = apply([
      {
        type: "SOURCES_LOADED",
        persisted: {},
        readiness: emptyReadiness,
        openWizard: true,
      },
      { type: "NEXT", readiness: emptyReadiness },
    ]);
    expect(onPermissions.viewStep).toBe("permissions");

    const late = reduceOnboarding(onPermissions, {
      type: "SOURCES_LOADED",
      persisted: { wizard_step: "connect" },
      readiness: readyAll,
      openWizard: true,
    });
    expect(late.viewStep).toBe("permissions");
    expect(late.bootstrap).toBe("ready");
  });

  it("late sources after timeout clear failed without RETRY", () => {
    const timedOut = reduceOnboarding(INITIAL_ONBOARDING_STATE, {
      type: "BOOTSTRAP_TIMEOUT",
    });
    const late = reduceOnboarding(timedOut, {
      type: "SOURCES_LOADED",
      persisted: {},
      readiness: emptyReadiness,
      openWizard: true,
    });
    expect(late.bootstrap).toBe("ready");
    expect(late.viewStep).toBe("welcome");
  });

  it("CONNECTED completes only on the connect step while the wizard is open", () => {
    const onWelcome = apply([
      {
        type: "SOURCES_LOADED",
        persisted: {},
        readiness: readyAll,
        openWizard: true,
      },
    ]);
    expect(
      reduceOnboarding(onWelcome, {
        type: "CONNECTED",
        at: "2026-01-04T00:00:00Z",
      }).persisted.completed_at,
    ).toBeFalsy();

    const onConnect = apply([
      {
        type: "SOURCES_LOADED",
        persisted: { wizard_step: "connect" },
        readiness: readyAll,
        openWizard: true,
      },
      { type: "CONNECTED", at: "2026-01-04T00:00:00Z" },
    ]);
    expect(onConnect.persisted.completed_at).toBeTruthy();
    expect(onConnect.wizardOpen).toBe(false);
  });

  it("COMPLETE and DISMISS close the wizard", () => {
    const open = apply([
      {
        type: "SOURCES_LOADED",
        persisted: {},
        readiness: emptyReadiness,
        openWizard: true,
      },
    ]);
    const dismissed = reduceOnboarding(open, {
      type: "DISMISS",
      at: "2026-01-02T00:00:00Z",
    });
    expect(dismissed.wizardOpen).toBe(false);
    expect(dismissed.persisted.dismissed_at).toBe("2026-01-02T00:00:00Z");

    const completed = reduceOnboarding(open, {
      type: "COMPLETE",
      at: "2026-01-03T00:00:00Z",
    });
    expect(completed.wizardOpen).toBe(false);
    expect(completed.persisted.completed_at).toBe("2026-01-03T00:00:00Z");
  });

  it("GOTO cannot skip unreadied forward steps", () => {
    const open = apply([
      {
        type: "SOURCES_LOADED",
        persisted: {},
        readiness: emptyReadiness,
        openWizard: true,
      },
    ]);
    const denied = reduceOnboarding(open, {
      type: "GOTO",
      step: "profile",
      readiness: emptyReadiness,
    });
    expect(denied.viewStep).toBe("welcome");

    const allowedBack = apply([
      {
        type: "SOURCES_LOADED",
        persisted: { wizard_step: "profile" },
        readiness: readyAll,
        openWizard: true,
      },
      { type: "GOTO", step: "welcome", readiness: readyAll },
    ]);
    expect(allowedBack.viewStep).toBe("welcome");
  });

  it("LOAD_FAILED opens retry without hydrating or marking dirty", () => {
    const failed = reduceOnboarding(INITIAL_ONBOARDING_STATE, {
      type: "LOAD_FAILED",
    });
    expect(failed.bootstrap).toBe("failed");
    expect(failed.bootstrapCause).toBe("error");
    expect(failed.wizardOpen).toBe(true);
    expect(failed.hydrated).toBe(false);
    expect(failed.persistDirty).toBe(false);
    expect(failed.persisted).toEqual({});
  });

  it("OPEN reopens the wizard without writing dismissed_at", () => {
    const closed = apply([
      {
        type: "SOURCES_LOADED",
        persisted: {},
        readiness: emptyReadiness,
        openWizard: true,
      },
      { type: "DISMISS", at: "2026-01-02T00:00:00Z" },
      { type: "OPEN", readiness: emptyReadiness },
    ]);
    expect(closed.wizardOpen).toBe(true);
    expect(closed.persisted.dismissed_at).toBe("2026-01-02T00:00:00Z");
  });

  it("CLOSE leaves the session without dismissed_at", () => {
    const open = apply([
      {
        type: "SOURCES_LOADED",
        persisted: {},
        readiness: emptyReadiness,
        openWizard: true,
      },
      { type: "CLOSE" },
    ]);
    expect(open.wizardOpen).toBe(false);
    expect(open.persisted.dismissed_at).toBeFalsy();
  });

  it("OPEN from connect with a not-ready service lands on permissions", () => {
    const opened = apply([
      {
        type: "SOURCES_LOADED",
        persisted: { wizard_step: "connect" },
        readiness: readyAll,
        openWizard: false,
      },
      { type: "OPEN", readiness: emptyReadiness },
    ]);
    expect(opened.viewStep).toBe("permissions");
    expect(opened.wizardOpen).toBe(true);
  });

  it("OPEN after COMPLETE with a stale service lands on permissions, not connect", () => {
    const opened = apply([
      {
        type: "SOURCES_LOADED",
        persisted: { wizard_step: "connect" },
        readiness: readyAll,
        openWizard: true,
      },
      { type: "COMPLETE", at: "2026-01-02T00:00:00Z" },
      { type: "OPEN", readiness: { ...readyAll, permissions_ready: false } },
    ]);
    expect(opened.viewStep).toBe("permissions");
  });

  it("OPEN with a ready service keeps the last view step", () => {
    const opened = apply([
      {
        type: "SOURCES_LOADED",
        persisted: { wizard_step: "connect" },
        readiness: readyAll,
        openWizard: false,
      },
      { type: "OPEN", readiness: readyAll },
    ]);
    expect(opened.viewStep).toBe("connect");
  });

  it("non-hydrated SOURCES_LOADED with persisted connect and not-ready service starts on permissions", () => {
    const loaded = reduceOnboarding(INITIAL_ONBOARDING_STATE, {
      type: "SOURCES_LOADED",
      persisted: { wizard_step: "connect" },
      readiness: emptyReadiness,
      openWizard: true,
    });
    expect(loaded.viewStep).toBe("permissions");
  });
});
