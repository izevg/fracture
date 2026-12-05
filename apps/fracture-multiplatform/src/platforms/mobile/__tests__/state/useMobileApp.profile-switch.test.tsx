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

describe("useMobileApp profile switching", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    __resetMockState("configured-offline");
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

  it("restarts an active VPN session when switching profiles", async () => {
    const startSpy = vi.spyOn(api, "startAndroidVpn");
    const stopSpy = vi.spyOn(api, "stopAndroidVpn");

    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.effectiveCapabilities?.profiles?.length ?? 0).toBeGreaterThan(1);
    });

    await act(async () => {
      await latest!.handleConnectionToggle();
    });
    await vi.waitFor(() => {
      expect(latest?.vpnConnected).toBe(true);
    });
    const startCallsBefore = startSpy.mock.calls.length;
    const stopCallsBefore = stopSpy.mock.calls.length;

    const nextTag = "proxy-reality-2";

    await act(async () => {
      await latest!.selectProfile(nextTag);
    });

    expect(latest!.selectedProfileTag).toBe(nextTag);
    expect(stopSpy.mock.calls.length).toBeGreaterThan(stopCallsBefore);
    expect(startSpy.mock.calls.length).toBeGreaterThan(startCallsBefore);

    startSpy.mockRestore();
    stopSpy.mockRestore();
  });

  it("switches profile without starting VPN when idle", async () => {
    const startSpy = vi.spyOn(api, "startAndroidVpn");

    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.effectiveCapabilities?.profiles?.length ?? 0).toBeGreaterThan(1);
    });

    const nextTag = "proxy-reality-2";

    await act(async () => {
      await latest!.selectProfile(nextTag);
    });

    expect(latest!.selectedProfileTag).toBe(nextTag);
    expect(startSpy).not.toHaveBeenCalled();

    startSpy.mockRestore();
  });
});
