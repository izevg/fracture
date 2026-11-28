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

describe("useMobileApp preview draft persistence", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    __resetMockState("wizard-first-run");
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
  });

  it("persistOnboardingDraft no-ops when patch values are unchanged", async () => {
    // Arrange
    const saveSpy = vi.spyOn(api, "saveMobileOnboarding");
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.runtime).not.toBeNull();
    });

    // Act — first write (serialized + 300ms debounce)
    await act(async () => {
      latest!.persistOnboardingDraft({
        draft_pending_profile_tag: "proxy-reality-1",
      });
    });
    await act(async () => {
      await new Promise((resolve) => {
        setTimeout(resolve, 350);
      });
    });
    const afterFirst = saveSpy.mock.calls.length;

    // Act — identical patch must not write again (prevents preview effect loops)
    await act(async () => {
      await latest!.persistOnboardingDraft({
        draft_pending_profile_tag: "proxy-reality-1",
      });
    });

    // Assert
    expect(afterFirst).toBeGreaterThan(0);
    expect(saveSpy.mock.calls.length).toBe(afterFirst);
    saveSpy.mockRestore();
  });

  it("completeOnboarding is idempotent and does not rewrite completed_at", async () => {
    // Arrange
    const saveSpy = vi.spyOn(api, "saveMobileOnboarding");
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.runtime).not.toBeNull();
    });

    // Act
    await act(async () => {
      await latest!.completeOnboarding();
    });
    const afterFirst = saveSpy.mock.calls.length;
    const completedAt = latest!.onboardingPersistence.completed_at;
    expect(completedAt).toBeTruthy();

    await act(async () => {
      await latest!.completeOnboarding();
    });

    // Assert — second call must not re-persist (prevents connect-step update loops)
    expect(saveSpy.mock.calls.length).toBe(afterFirst);
    expect(latest!.onboardingPersistence.completed_at).toBe(completedAt);
    saveSpy.mockRestore();
  });

  it("handlePreview on wizard-first-run returns supported profiles without crashing", async () => {
    // Arrange
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.runtime).not.toBeNull();
    });

    await act(async () => {
      latest!.handleSubscriptionUrlChange("https://example.com/subscription");
    });

    // Act
    await act(async () => {
      await latest!.handlePreview();
    });

    // Assert — falsifies empty mock preview / crash after successful preview
    expect(latest!.preview).not.toBeNull();
    expect(latest!.preview!.profile_count).toBeGreaterThan(0);
    expect(latest!.preview!.capabilities?.supported_profile_count).toBeGreaterThan(0);
    expect(latest!.busy).toBe(false);
  });
});
