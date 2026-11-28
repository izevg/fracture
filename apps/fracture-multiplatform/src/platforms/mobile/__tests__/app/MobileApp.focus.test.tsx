import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NAV_RAIL_MEDIA } from "@/features/navigation";

const navigateTo = vi.fn();

const appState = {
  screen: "connection" as
    | "connection"
    | "subscriptions"
    | "routing"
    | "advanced"
    | "setup-wizard",
};

vi.mock("@/shared/ipc/tauri", () => ({
  getDeviceProfile: () =>
    Promise.resolve({
      is_tv: true,
      has_touchscreen: false,
      sdk_int: 34,
    }),
}));

vi.mock("@/features/navigation", async () => {
  const actual = await vi.importActual<typeof import("@/features/navigation")>(
    "@/features/navigation",
  );
  return {
    ...actual,
    useNavMode: () => {
      document.documentElement.dataset.navMode = "tv";
      return "tv" as const;
    },
  };
});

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
  MobileConnectionScreen: () => (
    <div>
      <h2 tabIndex={-1} data-screen-heading="">
        Подключение
      </h2>
      <button type="button" data-connection-toggle="">
        toggle
      </button>
      <button type="button" data-testid="conn-secondary">
        secondary
      </button>
    </div>
  ),
  MobileSubscriptionsScreen: () => (
    <div>
      <h1 tabIndex={-1} data-screen-heading="">
        Подписки
      </h1>
      <button type="button" data-testid="subs-control">
        control
      </button>
    </div>
  ),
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

describe("MobileApp TV focus", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    navigateTo.mockReset();
    appState.screen = "connection";
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    installMatchMedia(true);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    delete window.__fractureBack;
    delete document.documentElement.dataset.navMode;
  });

  it("puts initial focus on the connection toggle in tv mode", () => {
    act(() => {
      root.render(<MobileApp />);
    });

    const toggle = container.querySelector("[data-connection-toggle]");
    expect(document.activeElement).toBe(toggle);
    expect(document.documentElement.dataset.navMode).toBe("tv");
  });

  it("moves focus to the screen heading on a first visit", () => {
    act(() => {
      root.render(<MobileApp />);
    });

    appState.screen = "subscriptions";
    act(() => {
      root.render(<MobileApp />);
    });

    const heading = container.querySelector("[data-screen-heading]");
    expect(heading?.textContent).toBe("Подписки");
    expect(document.activeElement).toBe(heading);
  });

  it("restores the last focused control when returning to a tab", () => {
    act(() => {
      root.render(<MobileApp />);
    });

    appState.screen = "subscriptions";
    act(() => {
      root.render(<MobileApp />);
    });

    const control = container.querySelector(
      "[data-testid='subs-control']",
    ) as HTMLButtonElement;
    act(() => {
      control.focus();
    });
    expect(document.activeElement).toBe(control);

    appState.screen = "connection";
    act(() => {
      root.render(<MobileApp />);
    });

    appState.screen = "subscriptions";
    act(() => {
      root.render(<MobileApp />);
    });

    const restored = container.querySelector("[data-testid='subs-control']");
    expect(document.activeElement).toBe(restored);
  });
});
