import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NAV_RAIL_MEDIA } from "@/features/navigation";
import {
  closeOpenSheets,
  registerSheetCloser,
  registerWizardBackHandler,
} from "@/features/navigation";

vi.mock("@/shared/ipc/tauri", () => ({
  getDeviceProfile: () =>
    Promise.resolve({
      is_tv: false,
      has_touchscreen: true,
      sdk_int: 34,
    }),
}));

const navigateTo = vi.fn();

const appState = {
  screen: "connection" as
    | "connection"
    | "subscriptions"
    | "routing"
    | "advanced"
    | "setup-wizard",
};

vi.mock("@/platforms/mobile/useMobileApp", () => ({
  useMobileApp: () => ({
    get screen() {
      return appState.screen;
    },
    navigateTo,
    runtime: null,
    shouldShowOnboardingWizard: false,
  }),
  vpnPhaseBadgeLabel: () => "idle",
}));

vi.mock("@/platforms/mobile/screens", () => ({
  MobileConnectionScreen: () => <div>connection-screen</div>,
  MobileSubscriptionsScreen: () => <div>subscriptions-screen</div>,
  MobileRoutingScreen: () => <div>routing-screen</div>,
  MobileAdvancedScreen: () => <div>advanced-screen</div>,
  MobileSetupWizardScreen: () => <div>wizard-screen</div>,
}));

import { MobileApp } from "@/platforms/mobile/MobileApp";

function installMatchMedia(matches: boolean) {
  window.matchMedia = vi.fn().mockImplementation((query: string) => ({
    matches: query === NAV_RAIL_MEDIA ? matches : false,
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }));
}

async function flushProfile() {
  await act(async () => {
    await Promise.resolve();
  });
}

describe("MobileApp navigation IA", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    navigateTo.mockReset();
    appState.screen = "connection";
    registerWizardBackHandler(null);
    closeOpenSheets();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    delete window.__fractureBack;
    delete document.documentElement.dataset.navMode;
  });

  it("shows a labeled bottom nav in portrait and reaches routing in one tap", async () => {
    installMatchMedia(false);

    act(() => {
      root.render(<MobileApp />);
    });
    await flushProfile();

    const nav = container.querySelector('[data-nav="bottom"]');
    expect(nav).not.toBeNull();
    expect(container.querySelector('[data-nav="rail"]')).toBeNull();
    expect(nav?.textContent).toContain("Подключение");
    expect(nav?.textContent).toContain("Подписки");
    expect(nav?.textContent).toContain("Маршруты");
    expect(nav?.textContent).toContain("Настройки");

    const routing = Array.from(nav!.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("Маршруты"),
    );
    expect(routing).toBeDefined();

    act(() => {
      routing?.click();
    });

    expect(navigateTo).toHaveBeenCalledWith("routing");
  });

  it("shows a labeled rail in landscape including wizard footer", () => {
    installMatchMedia(true);

    act(() => {
      root.render(<MobileApp />);
    });

    const rail = container.querySelector('[data-nav="rail"]');
    expect(rail).not.toBeNull();
    expect(container.querySelector('[data-nav="bottom"]')).toBeNull();
    expect(rail?.textContent).toContain("Маршруты");
    expect(rail?.textContent).toContain("Мастер");
    expect(container.querySelector('[aria-label="Мастер настройки"]')).not.toBeNull();
  });

  it("registers __fractureBack: secondary → connection, connection → unhandled", () => {
    installMatchMedia(false);

    act(() => {
      root.render(<MobileApp />);
    });

    expect(typeof window.__fractureBack).toBe("function");
    expect(window.__fractureBack?.()).toBe("unhandled");

    appState.screen = "routing";
    act(() => {
      root.render(<MobileApp />);
    });
    expect(window.__fractureBack?.()).toBe("handled");
    expect(navigateTo).toHaveBeenCalledWith("connection");
  });

  it("keeps data-nav-mode while the shell stays mounted across screens", () => {
    installMatchMedia(false);

    act(() => {
      root.render(<MobileApp />);
    });
    expect(document.documentElement.dataset.navMode).toBe("bottom");

    appState.screen = "routing";
    act(() => {
      root.render(<MobileApp />);
    });
    expect(document.documentElement.dataset.navMode).toBe("bottom");
  });

  it("closes a registered sheet before leaving the screen", () => {
    installMatchMedia(false);
    let closed = false;
    registerSheetCloser(() => {
      closed = true;
    });

    act(() => {
      root.render(<MobileApp />);
    });

    appState.screen = "subscriptions";
    expect(window.__fractureBack?.()).toBe("handled");
    expect(closed).toBe(true);
    expect(navigateTo).not.toHaveBeenCalled();
  });
});
