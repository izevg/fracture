import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";

vi.mock("sonner", () => ({
  toast: {
    error: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
  },
}));

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return {
    ...m,
    isTauriRuntime: () => true,
  };
});

import * as tauri from "@/shared/ipc/tauri";
import { __resetMockState } from "@/shared/ipc/mock";
import { ONBOARDING_BOOTSTRAP_TIMEOUT_MS } from "@/features/onboarding";

import { useDesktopApp } from "@/platforms/desktop/useDesktopApp";
import { DEFAULT_MIXED_PORT } from "@/shared/constants";

type ProbeSnapshot = Pick<
  DesktopAppState,
  | "activeScreen"
  | "bootstrapError"
  | "onboardingPersistence"
  | "setActiveScreen"
  | "navigateToSetupWizard"
  | "setNetworkDraft"
  | "handleSaveNetwork"
  | "onboardingNext"
  | "shouldShowOnboardingWizard"
  | "networkDraft"
>;

let latest: ProbeSnapshot = {
  activeScreen: "connection",
  bootstrapError: null,
  onboardingPersistence: {},
  setActiveScreen: () => {},
  navigateToSetupWizard: () => {},
  setNetworkDraft: () => {},
  handleSaveNetwork: async () => {},
  onboardingNext: () => {},
  shouldShowOnboardingWizard: false,
  networkDraft: {
    local_port: DEFAULT_MIXED_PORT,
    managed_network_services: [],
    manage_winhttp: false,
  },
};

function Probe() {
  const app = useDesktopApp();
  latest = {
    activeScreen: app.activeScreen,
    bootstrapError: app.bootstrapError,
    onboardingPersistence: app.onboardingPersistence,
    setActiveScreen: app.setActiveScreen,
    navigateToSetupWizard: app.navigateToSetupWizard,
    setNetworkDraft: app.setNetworkDraft,
    handleSaveNetwork: app.handleSaveNetwork,
    onboardingNext: app.onboardingNext,
    shouldShowOnboardingWizard: app.shouldShowOnboardingWizard,
    networkDraft: app.networkDraft,
  };
  return null;
}

describe("useDesktopApp onboarding bootstrap", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    latest = {
      activeScreen: "connection",
      bootstrapError: null,
      onboardingPersistence: {},
      setActiveScreen: () => {},
      navigateToSetupWizard: () => {},
      setNetworkDraft: () => {},
      handleSaveNetwork: async () => {},
      onboardingNext: () => {},
      shouldShowOnboardingWizard: false,
      networkDraft: {
        local_port: DEFAULT_MIXED_PORT,
        managed_network_services: [],
        manage_winhttp: false,
      },
    };
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("configured-offline: auto-completes and does not open wizard", async () => {
    __resetMockState("configured-offline");

    await act(async () => {
      root.render(<Probe />);
    });

    await vi.waitFor(() => {
      expect(latest.onboardingPersistence.completed_at).toBeTruthy();
    });

    expect(latest.activeScreen).not.toBe("setup-wizard");
    expect(latest.bootstrapError).toBeNull();
  });

  it("no-subscription: opens wizard on subscription step readiness", async () => {
    __resetMockState("no-subscription");

    await act(async () => {
      root.render(<Probe />);
    });

    await vi.waitFor(() => {
      expect(latest.activeScreen).toBe("setup-wizard");
    });

    expect(latest.onboardingPersistence.completed_at ?? null).toBeNull();
  });

  it("hung IPC for 8s sets bootstrapError recovery and opens wizard", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const hang = () => new Promise(() => {});
    vi.spyOn(tauri, "getConfig").mockImplementation(hang as typeof tauri.getConfig);
    vi.spyOn(tauri, "getRules").mockImplementation(hang as typeof tauri.getRules);
    vi.spyOn(tauri, "getStatus").mockImplementation(hang as typeof tauri.getStatus);
    vi.spyOn(tauri, "getMacosDaemonStatus").mockImplementation(
      hang as typeof tauri.getMacosDaemonStatus,
    );
    vi.spyOn(tauri, "getMacosServiceFreshness").mockImplementation(
      hang as typeof tauri.getMacosServiceFreshness,
    );
    vi.spyOn(tauri, "listenStatusUpdated").mockResolvedValue(() => {});

    await act(async () => {
      root.render(<Probe />);
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(ONBOARDING_BOOTSTRAP_TIMEOUT_MS);
    });

    expect(latest.bootstrapError).toMatch(/8/);
    expect(latest.activeScreen).toBe("setup-wizard");
  });

  it("returning user with delayed getConfig never sees the wizard or loses timestamps", async () => {
    __resetMockState("connected");
    const realGetConfig = tauri.getConfig;
    vi.spyOn(tauri, "getConfig").mockImplementation(async () => {
      await new Promise((resolve) => {
        setTimeout(resolve, 40);
      });
      return realGetConfig();
    });

    await act(async () => {
      root.render(<Probe />);
    });

    expect(latest.activeScreen).not.toBe("setup-wizard");
    expect(latest.shouldShowOnboardingWizard).toBe(false);

    await vi.waitFor(() => {
      expect(latest.onboardingPersistence.completed_at).toBeTruthy();
    });

    expect(latest.activeScreen).not.toBe("setup-wizard");
    expect(latest.onboardingPersistence.completed_at).toBe("2026-08-01T10:00:00.000Z");
    expect(latest.onboardingPersistence.vpn_disclosure_accepted_at).toBeTruthy();
    const saved = await tauri.getConfig();
    expect(saved.onboarding?.completed_at).toBe("2026-08-01T10:00:00.000Z");
  });

  it("save Network then wizard Next keeps port 10900 on disk", async () => {
    __resetMockState("no-subscription");

    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest.activeScreen).toBe("setup-wizard");
    });

    await act(async () => {
      latest.setNetworkDraft({
        ...latest.networkDraft,
        local_port: 10900,
      });
    });
    await act(async () => {
      await latest.handleSaveNetwork();
    });
    await act(async () => {
      latest.onboardingNext();
    });
    await act(async () => {
      await new Promise((resolve) => {
        setTimeout(resolve, 350);
      });
    });

    const saved = await tauri.getConfig();
    expect(saved.local_port).toBe(10900);
  });

  it("sidebar navigation works while the wizard is open and menu reopen sets wizardOpen", async () => {
    __resetMockState("no-subscription");

    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest.activeScreen).toBe("setup-wizard");
    });

    await act(async () => {
      latest.setActiveScreen("subscriptions");
    });
    expect(latest.activeScreen).toBe("subscriptions");

    await act(async () => {
      latest.navigateToSetupWizard();
    });
    expect(latest.activeScreen).toBe("setup-wizard");
    expect(latest.shouldShowOnboardingWizard).toBe(true);
  });
});
