import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("sonner", () => ({
  toast: {
    error: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
  },
}));

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return {
    ...m,
    isTauriRuntime: () => true,
  };
});

import * as api from "@/shared/ipc/tauri";
import { __resetMockState } from "@/shared/ipc/mock";

import { useMobileApp, type UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";

let latest: UseMobileAppReturn | null = null;

function Probe() {
  latest = useMobileApp();
  return null;
}

describe("useMobileApp onboarding hydration", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    latest = null;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    vi.restoreAllMocks();
  });

  it("returning user with delayed getMobileOnboarding never sees the wizard", async () => {
    __resetMockState("connected");
    const realLoad = api.getMobileOnboarding;
    vi.spyOn(api, "getMobileOnboarding").mockImplementation(async () => {
      await new Promise((resolve) => {
        setTimeout(resolve, 40);
      });
      return realLoad();
    });
    const saveSpy = vi.spyOn(api, "saveMobileOnboarding");

    await act(async () => {
      root.render(<Probe />);
    });

    expect(latest?.shouldShowOnboardingWizard).toBe(false);
    expect(latest?.screen).not.toBe("setup-wizard");

    await vi.waitFor(() => {
      expect(latest?.onboardingPersistence.completed_at).toBeTruthy();
    });

    expect(latest?.shouldShowOnboardingWizard).toBe(false);
    expect(latest?.screen).not.toBe("setup-wizard");
    expect(latest?.onboardingPersistence.completed_at).toBe(
      "2026-08-01T10:00:00.000Z",
    );
    expect(saveSpy).not.toHaveBeenCalled();
  });

  it("load failure shows retry and does not persist empty onboarding", async () => {
    __resetMockState("wizard-first-run");
    vi.spyOn(api, "getMobileOnboarding").mockRejectedValue(
      new Error("onboarding unavailable"),
    );
    const saveSpy = vi.spyOn(api, "saveMobileOnboarding");

    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.onboardingBootstrap).toBe("failed");
    });

    expect(latest?.shouldShowOnboardingWizard).toBe(true);
    expect(latest?.bootstrapError).toMatch(/8/);
    expect(saveSpy).not.toHaveBeenCalled();
  });
});
