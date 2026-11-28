import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NAV_RAIL_MEDIA } from "@/features/navigation";

const profile = { is_tv: true, has_touchscreen: false, sdk_int: 34 };
let resolveProfile: (value: typeof profile) => void = () => undefined;

vi.mock("@/shared/ipc/tauri", () => ({
  getDeviceProfile: () =>
    new Promise<typeof profile>((resolve) => {
      resolveProfile = resolve;
    }),
}));

const navigateTo = vi.fn();

vi.mock("@/platforms/mobile/useMobileApp", () => ({
  useMobileApp: () => ({
    screen: "connection",
    navigateTo,
    runtime: null,
    shouldShowOnboardingWizard: false,
  }),
  vpnPhaseBadgeLabel: () => "idle",
}));

vi.mock("@/platforms/mobile/screens", () => ({
  MobileConnectionScreen: () => (
    <div>
      <h1 tabIndex={-1} data-screen-heading="">
        Подключение
      </h1>
      <div role="tablist">
        <button type="button" role="tab" data-testid="tab-a">
          a
        </button>
      </div>
      <button type="button" data-connection-toggle="">
        toggle
      </button>
    </div>
  ),
  MobileSubscriptionsScreen: () => <div />,
  MobileRoutingScreen: () => <div />,
  MobileAdvancedScreen: () => <div />,
  MobileSetupWizardScreen: () => <div />,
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

function key(el: Element, name: string) {
  act(() => {
    el.dispatchEvent(
      new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }),
    );
  });
}

describe("MobileApp TV initial focus (async device profile)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    navigateTo.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    installMatchMedia(true);
    (document.activeElement as HTMLElement | null)?.blur();
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    delete window.__fractureBack;
    delete document.documentElement.dataset.navMode;
  });

  async function renderWithProfile(value: typeof profile) {
    act(() => root.render(<MobileApp />));
    await act(async () => {
      resolveProfile(value);
      await Promise.resolve();
    });
  }

  it("focuses the connect toggle when the profile resolves to TV, with zero key events", async () => {
    await renderWithProfile(profile);
    expect(document.documentElement.dataset.navMode).toBe("tv");
    expect(document.activeElement).toBe(
      container.querySelector("[data-connection-toggle]"),
    );
  });

  it("moves nothing on a touch phone profile", async () => {
    await renderWithProfile({ is_tv: false, has_touchscreen: true, sdk_int: 34 });
    expect(document.activeElement).toBe(document.body);
  });

  it("ArrowDown x4 walks the real rail in order", async () => {
    await renderWithProfile(profile);
    const rail = container.querySelector<HTMLElement>('[data-nav="rail"]');
    const items = Array.from(rail?.querySelectorAll<HTMLElement>("[data-roving-item]") ?? []);
    expect(items.length).toBeGreaterThanOrEqual(5);
    act(() => items[0]?.focus());
    const visited: Element[] = [];
    for (let i = 0; i < 4; i += 1) {
      key(document.activeElement ?? document.body, "ArrowDown");
      visited.push(document.activeElement as Element);
    }
    expect(visited).toEqual(items.slice(1, 5));
  });

  it("Left inside a tablist stays; Left from the heading goes to the rail", async () => {
    await renderWithProfile(profile);
    const tab = container.querySelector<HTMLElement>("[data-testid='tab-a']");
    act(() => tab?.focus());
    key(tab ?? document.body, "ArrowLeft");
    expect(document.activeElement).toBe(tab);

    const heading = container.querySelector<HTMLElement>("[data-screen-heading]");
    act(() => heading?.focus());
    key(heading ?? document.body, "ArrowLeft");
    const rail = container.querySelector('[data-nav="rail"]');
    expect(rail?.contains(document.activeElement)).toBe(true);
  });
});
