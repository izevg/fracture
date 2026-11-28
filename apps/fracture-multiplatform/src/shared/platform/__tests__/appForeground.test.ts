import { afterEach, describe, expect, it, vi } from "vitest";

import {
  initAppForeground,
  isAppForeground,
  subscribeAppForeground,
} from "@/shared/platform/appForeground";

vi.mock("@/shared/ipc/tauri", () => ({
  isTauriRuntime: () => false,
}));

describe("appForeground", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("tracks document visibility on mobile", () => {
    const cleanup = initAppForeground("mobile");
    const seen: boolean[] = [];
    const unsubscribe = subscribeAppForeground(() => {
      seen.push(isAppForeground());
    });

    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => "hidden",
    });
    document.dispatchEvent(new Event("visibilitychange"));

    expect(isAppForeground()).toBe(false);
    expect(seen.at(-1)).toBe(false);

    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => "visible",
    });
    document.dispatchEvent(new Event("visibilitychange"));

    expect(isAppForeground()).toBe(true);

    unsubscribe();
    cleanup();
  });
});
