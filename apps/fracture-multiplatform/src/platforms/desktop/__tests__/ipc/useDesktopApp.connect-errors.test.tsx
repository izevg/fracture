import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { readRelayPreference, saveRelayPreference } = vi.hoisted(() => ({
  readRelayPreference: vi.fn(async () => false),
  saveRelayPreference: vi.fn(async (_enabled: boolean) => {}),
}));

vi.mock("sonner", () => ({
  toast: { error: vi.fn(), success: vi.fn(), info: vi.fn() },
}));

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return {
    ...m,
    isTauriRuntime: () => true,
    getAllowRelayFallback: readRelayPreference,
    setAllowRelayFallback: saveRelayPreference,
  };
});

import { toast } from "sonner";

import { __resetMockState, __setMockConnectFailure, __setMockSupportedModes } from "@/shared/ipc/mock";
import { useDesktopApp } from "@/platforms/desktop/useDesktopApp";
import * as api from "@/shared/ipc/tauri";

let latest: ReturnType<typeof useDesktopApp> | null = null;

function Probe() {
  latest = useDesktopApp();
  return null;
}

describe("useDesktopApp connect errors and supported modes", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    localStorage.clear();
    latest = null;
    vi.clearAllMocks();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.restoreAllMocks();
  });

  async function mount() {
    __resetMockState("configured-offline");
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.baselineConfig).not.toBeNull();
      expect(latest?.status).not.toBeNull();
    });
  }

  it("exposes supported_modes and a notice when the persisted mode is unsupported", async () => {
    await mount();
    await act(async () => {
      await latest!.requestConnectionMode("tunnel");
    });
    await act(async () => {
      __setMockSupportedModes(["proxy"]);
    });
    await vi.waitFor(() => expect(latest!.supportedModes).toEqual(["proxy"]));
    expect(latest!.modeNotice).toEqual({ mode: "tunnel", fallback: "proxy" });
    // one-click switch is a user event -> SaveConfig
    await act(async () => {
      await latest!.requestConnectionMode("proxy");
    });
    expect(latest!.modeNotice).toBeNull();
  });

  it.each([
    ["unsupported", "Туннель недоступен"],
    ["egress_unreachable", "Сервер недоступен"],
  ])("Connect failing with %s shows typed copy and never reaches connected", async (kind, copy) => {
    await mount();
    if (kind === "unsupported") {
      await act(async () => {
        await latest!.requestConnectionMode("tunnel");
      });
    }
    __setMockConnectFailure(kind);
    await act(async () => {
      await latest!.handleConnectionToggle();
    });
    await vi.waitFor(() => expect(latest!.displayError).toContain(copy));
    expect(toast.error).toHaveBeenCalledWith(expect.stringContaining(copy));
    expect(toast.success).not.toHaveBeenCalled();
    expect(latest!.connectionPhase).not.toBe("connected");
  });

  it("success toast reflects the effective mode of the post-connect status", async () => {
    await mount();
    await act(async () => {
      await latest!.handleConnectionToggle();
    });
    await vi.waitFor(() => expect(toast.success).toHaveBeenCalled());
    expect(toast.success).toHaveBeenCalledWith(
      latest!.snapshot?.mode === "tunnel" ? "Туннель включён" : "Прокси включён",
    );
  });

  it("selects a relay directly and reconnects with fallback disabled when Direct is selected", async () => {
    await mount();
    const connect = vi.spyOn(api, "connect");
    const disconnect = vi.spyOn(api, "disconnect");
    const { paths } = await api.getTransportPaths(true);
    const relay = paths.find((path) => path.kind === "vk_turn");
    const direct = paths.find((path) => path.kind === "direct");
    if (!latest || !relay || !direct) throw new Error("Missing desktop transport fixtures");
    const selectPath = latest.selectTransportPath;

    await act(async () => {
      await Promise.all([selectPath(relay), selectPath(direct)]);
    });
    expect(connect).toHaveBeenCalledExactlyOnceWith(true, relay.id);
    expect(latest.preferredPathId).toBe(relay.id);
    expect(disconnect).not.toHaveBeenCalled();

    const selectDirect = latest.selectTransportPath;
    await act(async () => { await selectDirect(direct); });
    expect(disconnect).toHaveBeenCalledTimes(1);
    expect(connect).toHaveBeenNthCalledWith(2, false, null);
    expect(latest.preferredPathId).toBe("direct");
    expect(latest.connectionPhase).toBe("connected");
    expect(saveRelayPreference).not.toHaveBeenCalled();
  });

  it("keeps Direct by default and persists explicit consent before a relay retry", async () => {
    const order: string[] = [];
    const connect = vi.spyOn(api, "connect")
      .mockImplementationOnce(async () => { throw { kind: "egress_unreachable" }; })
      .mockImplementationOnce(async () => { order.push("connect"); });
    saveRelayPreference.mockImplementationOnce(async () => { order.push("save"); });
    await mount();

    await act(async () => {
      await latest!.handleConnectionToggle();
    });
    const offered = latest?.relayFallback.showOffer;
    await act(async () => {
      await latest!.relayFallback.retry();
    });

    expect(offered).toBe(true);
    expect(connect.mock.calls).toEqual([[false], [true]]);
    expect(saveRelayPreference).toHaveBeenCalledExactlyOnceWith(true);
    expect(order).toEqual(["save", "connect"]);
    expect(latest?.relayFallback.enabled).toBe(true);
    expect(latest?.relayFallback.showOffer).toBe(false);
  });

  it("does not offer relay after a typed denied request", async () => {
    vi.spyOn(api, "connect").mockRejectedValueOnce({ kind: "unauthorized" });
    await mount();

    await act(async () => { await latest!.handleConnectionToggle(); });

    expect(latest?.relayFallback.showOffer).toBe(false);
    expect(saveRelayPreference).not.toHaveBeenCalled();
  });

  it("changes the setting without connecting and uses it only on the next start", async () => {
    const connect = vi.spyOn(api, "connect").mockResolvedValue();
    await mount();

    await act(async () => { await latest!.relayFallback.setEnabled(true); });
    const startsAfterChangingSetting = connect.mock.calls.length;
    await act(async () => { await latest!.handleConnectionToggle(); });

    expect(startsAfterChangingSetting).toBe(0);
    expect(saveRelayPreference).toHaveBeenCalledExactlyOnceWith(true);
    expect(connect).toHaveBeenCalledExactlyOnceWith(true);
  });

  it("does not retry an outdated offer when connection mode changes during the save", async () => {
    const connect = vi.spyOn(api, "connect").mockRejectedValueOnce({ kind: "egress_unreachable" });
    let finishSave = () => {};
    const save = new Promise<void>((resolve) => { finishSave = resolve; });
    saveRelayPreference.mockReturnValueOnce(save);
    await mount();
    await act(async () => { await latest!.handleConnectionToggle(); });

    let retry: Promise<void> | undefined;
    await act(async () => { retry = latest?.relayFallback.retry(); });
    await act(async () => { await latest!.requestConnectionMode("tunnel"); });
    await act(async () => { finishSave(); await retry; });

    expect(latest?.connectionMode).toBe("tunnel");
    expect(connect).toHaveBeenCalledExactlyOnceWith(false);
    expect(latest?.relayFallback.showOffer).toBe(false);
  });

  it("locks the preference during an attempt and offers retry when Direct fails", async () => {
    let failConnect = () => {};
    const direct = new Promise<void>((_, reject) => {
      failConnect = () => reject({ kind: "egress_unreachable" });
    });
    const connect = vi.spyOn(api, "connect").mockReturnValueOnce(direct);
    await mount();

    let connecting: Promise<void> | undefined;
    await act(async () => { connecting = latest?.handleConnectionToggle(); });
    const lockedDuringStart = latest?.relayFallback.disabled;
    await act(async () => { failConnect(); await connecting; });

    expect(connect).toHaveBeenCalledExactlyOnceWith(false);
    expect(lockedDuringStart).toBe(true);
    expect(latest?.relayFallback.disabled).toBe(false);
    expect(latest?.relayFallback.showOffer).toBe(true);
  });

  it("does not start with previous consent while a preference write is pending", async () => {
    const connect = vi.spyOn(api, "connect").mockResolvedValue();
    let finishSave = () => {};
    const save = new Promise<void>((resolve) => { finishSave = resolve; });
    saveRelayPreference.mockReturnValueOnce(save);
    await mount();

    let saving: Promise<void> | undefined;
    await act(async () => { saving = latest?.relayFallback.setEnabled(true); });
    const startLockedDuringSave = latest?.connectionPolicy.disabled;
    await act(async () => { await latest?.handleConnectionToggle(); });
    const startsDuringSave = connect.mock.calls.length;
    await act(async () => { finishSave(); await saving; });
    await act(async () => { await latest?.handleConnectionToggle(); });

    expect(startLockedDuringSave).toBe(true);
    expect(startsDuringSave).toBe(0);
    expect(connect).toHaveBeenCalledExactlyOnceWith(true);
  });
});
