import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { initAppForeground } from "@/shared/platform/appForeground";

vi.mock("sonner", () => ({
  toast: {
    error: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
    message: vi.fn(),
  },
}));

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return {
    ...m,
    isTauriRuntime: () => true,
  };
});

import { toast } from "sonner";

import * as api from "@/shared/ipc/tauri";
import { __mockVpnDialogCount, __resetMockState, __setMockVpnConsent } from "@/shared/ipc/mock";

import { useMobileApp, type UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";

let latest: UseMobileAppReturn | null = null;

function Probe() {
  latest = useMobileApp();
  return null;
}

describe("useMobileApp permission resume refresh", () => {
  let container: HTMLDivElement;
  let root: Root;
  let cleanupForeground: (() => void) | undefined;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    __resetMockState("wizard-first-run");
    latest = null;
    cleanupForeground = initAppForeground("mobile");
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    cleanupForeground?.();
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => "visible",
    });
  });

  it("refreshes permissionStatus when app returns to foreground", async () => {
    // Arrange
    const statusSpy = vi.spyOn(api, "getAndroidPermissionStatus");
    const runtimeSpy = vi.spyOn(api, "getMobileRuntimeStatus");
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.permissionStatus).not.toBeNull();
    });
    const statusCallsAfterMount = statusSpy.mock.calls.length;
    const runtimeCallsAfterMount = runtimeSpy.mock.calls.length;
    expect(statusCallsAfterMount).toBeGreaterThan(0);
    expect(runtimeCallsAfterMount).toBeGreaterThan(0);

    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => "hidden",
    });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });

    // Act — return from Android Settings
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => "visible",
    });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });

    // Assert — falsifies resume that only reloads VPN
    await vi.waitFor(() => {
      expect(statusSpy.mock.calls.length).toBeGreaterThan(statusCallsAfterMount);
      expect(runtimeSpy.mock.calls.length).toBeGreaterThan(runtimeCallsAfterMount);
    });
    statusSpy.mockRestore();
    runtimeSpy.mockRestore();
  });

  it("does not relaunch the VPN consent dialog on focus after the user denied it", async () => {
    __setMockVpnConsent("denied");
    const checkSpy = vi.spyOn(api, "checkAndroidVpnPermission");
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.permissionStatus).not.toBeNull();
    });

    await act(async () => {
      await latest!.requestVpnPermission();
    });
    expect(__mockVpnDialogCount()).toBe(1);

    for (let i = 0; i < 2; i += 1) {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => "hidden",
      });
      await act(async () => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => "visible",
      });
      await act(async () => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
      await new Promise((r) => setTimeout(r, 120));
    }
    // Denied dialog returned needs_user_action=false (Kotlin parity): nothing pending,
    // so resume never re-checks passively.
    expect(checkSpy.mock.calls.length).toBe(0);

    // The dialog was never launched again.
    expect(__mockVpnDialogCount()).toBe(1);
    checkSpy.mockRestore();
  });

  it("applies permissionStatusChanged plugin events without cold start", async () => {
    // Arrange
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.permissionStatus).not.toBeNull();
    });
    expect(latest?.permissionStatus?.notifications_enabled).not.toBe(true);

    // Act — native onResume emit path (mock settings open)
    await act(async () => {
      await api.openAndroidSettings("app_details");
    });

    // Assert
    await vi.waitFor(() => {
      expect(latest?.permissionStatus?.notifications_enabled).toBe(true);
      expect(latest?.permissionStatus?.battery_optimization_ignored).toBe(true);
    });
  });

  it("does not toast settings open as a successful change", async () => {
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.handleOpenAndroidSettings).toBeTypeOf("function");
    });

    await act(async () => {
      await latest?.handleOpenAndroidSettings("app_notifications");
    });

    expect(toast.success).not.toHaveBeenCalledWith("Открыты настройки Android");
    expect(toast.info).toHaveBeenCalledWith("Вернитесь в приложение после изменения");
  });
});

describe("useMobileApp startAndroidVpn reply", () => {
  it("does not toast or apply a terminal state from the pre-START reply", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    __resetMockState("configured-offline");
    __setMockVpnConsent("granted");
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const startSpy = vi.spyOn(api, "startAndroidVpn").mockResolvedValue({
      state: "error",
      message: "stale pre-start error",
      active_outbound: null,
      listening: false,
      seq: 9999,
      session_id: "s",
    } as Awaited<ReturnType<typeof api.startAndroidVpn>>);
    vi.mocked(toast.error).mockClear();
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.permissionStatus).not.toBeNull();
    });
    await vi.waitFor(() => {
      expect(latest?.connectionPolicy.disabled).toBe(false);
    });
    await act(async () => {
      await latest!.handleConnectionToggle();
    });
    expect(startSpy).toHaveBeenCalled();
    expect(toast.error).not.toHaveBeenCalledWith("stale pre-start error");
    expect(latest?.vpnStatus?.state).not.toBe("error");
    act(() => root.unmount());
    container.remove();
    startSpy.mockRestore();
  });
});

describe("useMobileApp relay fallback", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    localStorage.clear();
    __resetMockState("configured-offline");
    __setMockVpnConsent("granted");
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.restoreAllMocks();
  });

  async function mountConnection() {
    await act(async () => root.render(<Probe />));
    await vi.waitFor(() => expect(latest?.connectionPolicy.disabled).toBe(false));
  }

  it("retries a typed Direct egress failure after opting in", async () => {
    const start = vi.spyOn(api, "startAndroidVpn")
      .mockRejectedValueOnce({ kind: "connect_probe_exhausted" })
      .mockResolvedValueOnce({ state: "connecting", listening: false });
    await mountConnection();

    await act(async () => { await latest!.handleConnectionToggle(); });
    const offered = latest?.relayFallback.showOffer;
    await act(async () => { await latest!.relayFallback.retry(); });

    expect(offered).toBe(true);
    expect(start.mock.calls).toEqual([[false], [true]]);
    expect(await api.getAllowRelayFallback()).toBe(true);
    expect(latest?.relayFallback.showOffer).toBe(false);
  });

  it("does not offer fallback on unrelated errors or from a stale pre-START snapshot", async () => {
    const start = vi.spyOn(api, "startAndroidVpn")
      .mockRejectedValueOnce({ kind: "unauthorized" })
      .mockResolvedValueOnce({
        state: "error",
        listening: false,
        connect_method: { source: "profile", probing: false, error_kind: "connect_probe_exhausted" },
      });
    await mountConnection();

    await act(async () => { await latest!.handleConnectionToggle(); });
    const offeredAfterDenied = latest?.relayFallback.showOffer;
    await act(async () => { await latest!.handleConnectionToggle(); });

    expect(start.mock.calls).toEqual([[false], [false]]);
    expect(offeredAfterDenied).toBe(false);
    expect(latest?.relayFallback.showOffer).toBe(false);
    expect(await api.getAllowRelayFallback()).toBe(false);
  });
});
