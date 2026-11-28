import { describe, expect, it } from "vitest";

import {
  areDesktopBootstrapSourcesLoaded,
  canAdvanceWizardStep,
  canFinalizeOnboardingBootstrap,
  canNavigateToWizardStep,
  deriveDesktopOnboarding,
  deriveMobileOnboarding,
  deriveOnboardingCompletionMilestone,
  ONBOARDING_STEPS,
  ONBOARDING_WIZARD_STEPS,
  resolveBootstrapWizardOpen,
  resolveWizardReadinessIndex,
  resolveWizardStepIndex,
  shouldAutoOpenWizard,
  shouldSilentCompleteOnboarding,
} from "@/features/onboarding/state/readiness";
import { DEFAULT_MIXED_PORT } from "@/shared/constants";

const baseStatus = {
  label: "disabled" as const,
  snapshot: {
    service: {
      state: "running" as const,
      subscription: { profile_count: 0 },
    },
    engine: { running: false, listening: false, port: DEFAULT_MIXED_PORT, xray_bin_found: true },
    proxy: { enabled: false, user_proxy_enabled: false, winhttp_enabled: false },
  },
};

const capabilitiesWithProfile = {
  supported_profile_count: 2,
  unsupported_profile_count: 0,
  profiles: [
    {
      tag: "node-1",
      display_name: "Node 1",
      protocol: "vless" as const,
      transport: "tcp" as const,
      security: "reality" as const,
      supported: true,
    },
    {
      tag: "node-2",
      display_name: "Node 2",
      protocol: "vless" as const,
      transport: "ws" as const,
      security: "tls" as const,
      supported: true,
    },
  ],
};

const androidRuntime = {
  platform: "android",
  vpn_phase: "experimental" as const,
  xray_integration: "gomobile_aar_preferred",
  message: "ok",
  setup_steps: [],
};

describe("onboardingReadiness", () => {
  it("maps phases to wizard step indices", () => {
    expect(resolveWizardStepIndex("welcome")).toBe(0);
    expect(resolveWizardStepIndex("subscription")).toBe(
      ONBOARDING_STEPS.findIndex((step) => step.phase === "subscription"),
    );
    expect(resolveWizardStepIndex("complete")).toBe(ONBOARDING_STEPS.length - 1);
  });

  it("clamps complete phase so wizard never indexes past last step", () => {
    const maxWizardIndex = ONBOARDING_WIZARD_STEPS.length - 1;
    expect(resolveWizardReadinessIndex("complete")).toBe(maxWizardIndex);
    expect(resolveWizardReadinessIndex("connect")).toBe(maxWizardIndex);
    expect(ONBOARDING_WIZARD_STEPS[resolveWizardReadinessIndex("complete")]?.id).toBe(
      "connect",
    );
    // Regression: unclamped complete index selected undefined step → blank/black wizard body.
    expect(resolveWizardStepIndex("complete")).toBeGreaterThan(maxWizardIndex);
  });

  it("derives desktop permissions phase on bootstrap error", () => {
    const readiness = deriveDesktopOnboarding({
      bootstrapError: "IPC failed",
      status: null,
      hasInstalledSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      isConnected: false,
      platform: "windows",
    });

    expect(readiness.phase).toBe("permissions");
    expect(readiness.runtime_ready).toBe(false);
    expect(readiness.blockers.length).toBeGreaterThan(0);
    expect(readiness.blockers.some((b) => b.includes("Служба Fracture недоступна"))).toBe(
      true,
    );
    expect(readiness.blockers.join(" ")).not.toMatch(/\bIPC\b/);
    expect(readiness.recommended).toContain("мастер");
  });

  it("uses plain service-unavailable copy when desktop status is not loaded", () => {
    const readiness = deriveDesktopOnboarding({
      bootstrapError: null,
      status: null,
      hasInstalledSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      isConnected: false,
      platform: "windows",
    });

    expect(readiness.phase).toBe("permissions");
    expect(readiness.blockers).toContain("Служба Fracture недоступна.");
    expect(readiness.blockers.join(" ")).not.toMatch(/\bIPC\b/);
  });

  it("derives desktop subscription phase when service is ready", () => {
    const readiness = deriveDesktopOnboarding({
      bootstrapError: null,
      status: baseStatus,
      hasInstalledSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      isConnected: false,
      platform: "windows",
    });

    expect(readiness.phase).toBe("subscription");
    expect(readiness.has_subscription).toBe(false);
  });

  it("derives desktop complete when all milestones pass", () => {
    const readiness = deriveDesktopOnboarding({
      bootstrapError: null,
      status: { ...baseStatus, label: "connected" },
      hasInstalledSubscription: true,
      capabilities: capabilitiesWithProfile,
      selectedProfileTag: "node-1",
      isConnected: true,
      platform: "windows",
    });

    expect(readiness.phase).toBe("complete");
    expect(readiness.has_supported_profile).toBe(true);
  });

  it("treats stale unsupported profile tag as incomplete onboarding", () => {
    const readiness = deriveDesktopOnboarding({
      bootstrapError: null,
      status: baseStatus,
      hasInstalledSubscription: true,
      capabilities: capabilitiesWithProfile,
      selectedProfileTag: "removed-node",
      isConnected: false,
      platform: "windows",
    });

    expect(readiness.phase).toBe("profile");
    expect(readiness.has_supported_profile).toBe(false);
    expect(readiness.blockers.some((blocker) => blocker.includes("недоступен"))).toBe(
      true,
    );
  });

  it("requires macos daemon enabled for desktop runtime", () => {
    const readiness = deriveDesktopOnboarding({
      bootstrapError: null,
      status: baseStatus,
      hasInstalledSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      isConnected: false,
      platform: "macos",
      macosDaemon: {
        status: "not_registered",
        plist_name: "test",
        message: "not registered",
      },
    });

    expect(readiness.phase).toBe("permissions");
    expect(readiness.runtime_ready).toBe(false);
  });

  it("derives mobile permissions phase without vpn permission", () => {
    const readiness = deriveMobileOnboarding({
      runtime: androidRuntime,
      hasStoredSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      vpnStatus: { state: "permission_required", listening: false },
      setupSteps: [
        {
          id: "vpn_permission",
          title: "VPN",
          description: "",
          status: "incomplete",
          recommended: true,
          action: null,
        },
      ],
    });

    expect(readiness.phase).toBe("permissions");
    expect(readiness.permissions_ready).toBe(false);
  });

  it("uses loading copy when mobile runtime is not ready yet", () => {
    const readiness = deriveMobileOnboarding({
      runtime: null,
      hasStoredSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      vpnStatus: null,
    });

    expect(readiness.phase).toBe("permissions");
    expect(readiness.blockers).toContain("Статус ещё загружается.");
    expect(readiness.blockers.join(" ")).not.toMatch(/\bruntime\b/i);
  });

  it("derives mobile complete when vpn is connected", () => {
    const readiness = deriveMobileOnboarding({
      runtime: androidRuntime,
      hasStoredSubscription: true,
      capabilities: capabilitiesWithProfile,
      selectedProfileTag: "node-1",
      vpnStatus: { state: "connected", listening: true },
      setupSteps: [
        {
          id: "vpn_permission",
          title: "VPN",
          description: "",
          status: "complete",
          recommended: true,
          action: null,
        },
      ],
    });

    expect(readiness.phase).toBe("complete");
  });

  it("auto-opens wizard for incomplete onboarding without persistence", () => {
    const readiness = deriveDesktopOnboarding({
      bootstrapError: null,
      status: baseStatus,
      hasInstalledSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      isConnected: false,
      platform: "windows",
    });

    expect(shouldAutoOpenWizard(readiness, null)).toBe(true);
    expect(
      shouldAutoOpenWizard(readiness, { dismissed_at: "2026-01-01T00:00:00Z" }),
    ).toBe(false);
    expect(
      shouldAutoOpenWizard(readiness, { completed_at: "2026-01-01T00:00:00Z" }),
    ).toBe(false);
  });

  it("auto-opens wizard on critical bootstrap blocker", () => {
    const readiness = deriveDesktopOnboarding({
      bootstrapError: "IPC failed",
      status: null,
      hasInstalledSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      isConnected: false,
      platform: "windows",
    });

    expect(shouldAutoOpenWizard(readiness, null, "IPC failed")).toBe(true);
  });

  it("milestone is true without connection (unlike phase complete)", () => {
    // Arrange — sub + profile, proxy OFF
    const readiness = deriveDesktopOnboarding({
      bootstrapError: null,
      status: baseStatus,
      hasInstalledSubscription: true,
      capabilities: capabilitiesWithProfile,
      selectedProfileTag: "node-1",
      isConnected: false,
      platform: "windows",
    });

    // Act + Assert — falsifies requiring connection for milestone
    expect(readiness.phase).toBe("connect");
    expect(deriveOnboardingCompletionMilestone(readiness)).toBe(true);
  });

  it("dismissed_at blocks silent complete even when milestone is met", () => {
    // Arrange
    const readiness = {
      has_subscription: true,
      has_supported_profile: true,
    };

    // Act
    const shouldComplete = shouldSilentCompleteOnboarding({
      allSourcesLoaded: true,
      bootstrapError: null,
      milestone: deriveOnboardingCompletionMilestone(readiness),
      completedAt: null,
      dismissedAt: "2026-01-01T00:00:00Z",
    });

    // Assert — falsifies ignoring dismissed_at / calling completeOnboarding
    expect(shouldComplete).toBe(false);
  });

  it("bootstrap gate waits until all loaded flags are true", () => {
    // Arrange — config arrived, status still loading
    const partial = areDesktopBootstrapSourcesLoaded({
      configLoaded: true,
      statusLoaded: false,
      macosDaemonLoaded: true,
      onboardingLoaded: true,
    });

    // Act
    const canNavPartial = canFinalizeOnboardingBootstrap({
      allSourcesLoaded: partial,
      bootstrapError: null,
    });
    const all = areDesktopBootstrapSourcesLoaded({
      configLoaded: true,
      statusLoaded: true,
      macosDaemonLoaded: true,
      onboardingLoaded: true,
    });
    const canNavAll = canFinalizeOnboardingBootstrap({
      allSourcesLoaded: all,
      bootstrapError: null,
    });

    // Assert — falsifies marking initialOnboardingNavDone on baselineConfig alone
    expect(partial).toBe(false);
    expect(canNavPartial).toBe(false);
    expect(all).toBe(true);
    expect(canNavAll).toBe(true);
  });

  it("bootstrapError opens wizard even with completed_at", () => {
    // Arrange
    const readiness = deriveDesktopOnboarding({
      bootstrapError: null,
      status: { ...baseStatus, label: "connected" },
      hasInstalledSubscription: true,
      capabilities: capabilitiesWithProfile,
      selectedProfileTag: "node-1",
      isConnected: true,
      platform: "windows",
      onboarding: { completed_at: "2026-01-01T00:00:00Z" },
    });

    // Act + Assert — recovery path; falsifies hardcoding null / skipping completed_at
    expect(
      shouldAutoOpenWizard(
        readiness,
        { completed_at: "2026-01-01T00:00:00Z" },
        "IPC dead",
      ),
    ).toBe(true);
    expect(
      resolveBootstrapWizardOpen({
        milestone: true,
        dismissedAt: null,
        bootstrapError: "IPC dead",
        readiness,
        persistence: { completed_at: "2026-01-01T00:00:00Z" },
      }),
    ).toBe(true);
  });

  it("sync-suppress skips wizard when milestone met before completed_at settles", () => {
    // Arrange — phase connect (proxy off), milestone true, no persistence yet
    const readiness = deriveDesktopOnboarding({
      bootstrapError: null,
      status: baseStatus,
      hasInstalledSubscription: true,
      capabilities: capabilitiesWithProfile,
      selectedProfileTag: "node-1",
      isConnected: false,
      platform: "windows",
    });

    // Act
    const open = resolveBootstrapWizardOpen({
      milestone: deriveOnboardingCompletionMilestone(readiness),
      dismissedAt: null,
      bootstrapError: null,
      readiness,
      persistence: {},
    });

    // Assert — falsifies opening wizard on phase=connect despite milestone
    expect(readiness.phase).toBe("connect");
    expect(shouldAutoOpenWizard(readiness, {}, null)).toBe(true);
    expect(open).toBe(false);
  });

  it("passes real bootstrapError into nav decision (hardcode null regression)", () => {
    const readiness = deriveDesktopOnboarding({
      bootstrapError: "timeout",
      status: null,
      hasInstalledSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      isConnected: false,
      platform: "windows",
    });

    // Act — timeout must not force completed users back into the wizard
    const withNull = shouldAutoOpenWizard(
      readiness,
      { completed_at: "2026-01-01T00:00:00Z" },
      null,
    );
    const withTimeout = resolveBootstrapWizardOpen({
      milestone: false,
      dismissedAt: null,
      bootstrapError: "timeout",
      timeout: true,
      readiness,
      persistence: { completed_at: "2026-01-01T00:00:00Z" },
    });

    // Assert
    expect(withNull).toBe(false);
    expect(withTimeout).toBe(false);
  });

  it("does not treat VPN connected state as mobile permission grant", () => {
    const readiness = deriveMobileOnboarding({
      runtime: androidRuntime,
      hasStoredSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      vpnStatus: { state: "connected", listening: true },
      setupSteps: [
        {
          id: "vpn_permission",
          title: "VPN",
          description: "",
          status: "incomplete",
          recommended: true,
          action: null,
        },
      ],
    });

    expect(readiness.permissions_ready).toBe(false);
    expect(readiness.phase).toBe("permissions");
  });

  it("accepts checkVpnPermission grant without using VPN state", () => {
    const readiness = deriveMobileOnboarding({
      runtime: androidRuntime,
      hasStoredSubscription: false,
      capabilities: null,
      selectedProfileTag: null,
      vpnStatus: { state: "disconnected", listening: false },
      vpnPermissionGranted: true,
      setupSteps: [
        {
          id: "vpn_permission",
          title: "VPN",
          description: "",
          status: "incomplete",
          recommended: true,
          action: null,
        },
      ],
    });

    expect(readiness.permissions_ready).toBe(true);
    expect(readiness.phase).toBe("subscription");
  });

  it("gates wizard forward navigation by readiness index", () => {
    expect(canAdvanceWizardStep(2, 2)).toBe(false);
    expect(canAdvanceWizardStep(2, 3)).toBe(true);
    expect(canNavigateToWizardStep(3, 2)).toBe(false);
    expect(canNavigateToWizardStep(2, 2)).toBe(true);
  });
});

describe("deriveDesktopOnboarding service staleness", () => {
  const input = {
    bootstrapError: null,
    status: baseStatus as never,
    hasInstalledSubscription: true,
    capabilities: capabilitiesWithProfile as never,
    selectedProfileTag: "node-1",
    isConnected: false,
    macosDaemon: {
      status: "enabled" as const,
      plist_name: "x",
      message: "",
    },
    platform: "macos" as const,
  };

  it("enabled and fresh service is permissions_ready", () => {
    expect(deriveDesktopOnboarding({ ...input, macosServiceStale: false }).permissions_ready).toBe(true);
  });

  it("enabled but stale service is not permissions_ready", () => {
    const readiness = deriveDesktopOnboarding({ ...input, macosServiceStale: true });
    expect(readiness.permissions_ready).toBe(false);
    expect(readiness.phase).toBe("permissions");
    expect(readiness.blockers.length).toBeGreaterThan(0);
  });
});
