import { createElement } from "react";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  NAV_RAIL_MEDIA,
  readDevNavOverride,
  resolveNavMode,
  useNavMode,
} from "@/features/navigation/useNavMode";

type MediaListener = () => void;

function installMatchMedia(matches: boolean) {
  const listeners = new Set<MediaListener>();
  const media = {
    matches,
    media: NAV_RAIL_MEDIA,
    addEventListener: (_event: string, listener: EventListener) => {
      listeners.add(listener as MediaListener);
    },
    removeEventListener: (_event: string, listener: EventListener) => {
      listeners.delete(listener as MediaListener);
    },
    dispatch: (next: boolean) => {
      media.matches = next;
      for (const listener of listeners) {
        listener();
      }
    },
  };

  window.matchMedia = vi.fn().mockImplementation(() => media);
  return media;
}

function Probe({ isTv }: { isTv?: boolean }) {
  const mode = useNavMode(isTv === undefined ? undefined : { is_tv: isTv });
  return createElement("span", { "data-testid": "mode" }, mode);
}

describe("resolveNavMode", () => {
  it("uses bottom for portrait phone and rail for landscape or tablet", () => {
    expect(resolveNavMode(false)).toBe("bottom");
    expect(resolveNavMode(true)).toBe("rail");
  });

  it("forces tv when DeviceProfile.is_tv is set", () => {
    expect(resolveNavMode(false, { is_tv: true })).toBe("tv");
    expect(resolveNavMode(true, { is_tv: true })).toBe("tv");
  });

  it("lets a dev override win over profile and rail", () => {
    expect(resolveNavMode(false, { is_tv: false }, "tv")).toBe("tv");
    expect(readDevNavOverride("?nav=tv")).toBe("tv");
    expect(readDevNavOverride("?nav=nope")).toBeNull();
  });
});

describe("useNavMode", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    delete document.documentElement.dataset.navMode;
  });

  it("follows matchMedia and writes data-nav-mode", () => {
    const media = installMatchMedia(false);

    act(() => {
      root.render(createElement(Probe));
    });

    expect(container.textContent).toBe("bottom");
    expect(document.documentElement.dataset.navMode).toBe("bottom");

    act(() => {
      media.dispatch(true);
    });

    expect(container.textContent).toBe("rail");
    expect(document.documentElement.dataset.navMode).toBe("rail");
  });

  it("exposes tv when the optional device profile says so", () => {
    installMatchMedia(false);

    act(() => {
      root.render(createElement(Probe, { isTv: true }));
    });

    expect(container.textContent).toBe("tv");
    expect(document.documentElement.dataset.navMode).toBe("tv");
  });

  it("keeps data-nav-mode set when a consumer receives mode as a prop", () => {
    installMatchMedia(false);
    const Child = ({ mode }: { mode: string }) =>
      createElement("span", null, mode);
    const Shell = () => {
      const mode = useNavMode();
      return createElement(Child, { mode });
    };

    act(() => {
      root.render(createElement(Shell));
    });

    expect(container.textContent).toBe("bottom");
    expect(document.documentElement.dataset.navMode).toBe("bottom");
  });
});
