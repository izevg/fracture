import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("sonner", () => ({
  toast: { error: vi.fn(), success: vi.fn(), info: vi.fn() },
}));

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return { ...m, isTauriRuntime: () => true };
});

import * as api from "@/shared/ipc/tauri";
import { __resetMockState } from "@/shared/ipc/mock";

import { useDesktopApp } from "@/platforms/desktop/useDesktopApp";

let latest: ReturnType<typeof useDesktopApp> | null = null;

function Probe() {
  latest = useDesktopApp();
  return null;
}

describe("useDesktopApp connection mode switch", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    localStorage.clear();
    latest = null;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.restoreAllMocks();
  });

  async function mount(scenario: "connected" | "configured-offline") {
    __resetMockState(scenario);
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.baselineConfig).not.toBeNull();
      expect(latest?.status).not.toBeNull();
    });
  }

  it("while connected: confirm then exactly one SaveConfig, no Connect", async () => {
    await mount("connected");
    const calls: string[] = [];
    const save = api.saveConfig;
    vi.spyOn(api, "saveConfig").mockImplementation(async (config) => {
      calls.push(`save:${config.connection_mode}`);
      return save(config);
    });
    vi.spyOn(api, "connect").mockImplementation(async () => {
      calls.push("connect");
    });

    await act(async () => {
      await latest!.requestConnectionMode("tunnel");
    });
    expect(latest!.pendingConnectionMode).toBe("tunnel");
    expect(calls).toEqual([]);

    await act(async () => {
      await latest!.confirmConnectionMode();
    });
    expect(calls).toEqual(["save:tunnel"]);
    expect(latest!.pendingConnectionMode).toBeNull();
    expect(latest!.baselineConfig!.connection_mode).toBe("tunnel");
  });

  it("while disconnecting: blocks the switch, no dialog, no writes", async () => {
    await mount("connected");
    const saveSpy = vi.spyOn(api, "saveConfig");
    const connectSpy = vi.spyOn(api, "connect");
    act(() => {
      void latest!.handleConnectionToggle();
    });
    await vi.waitFor(() => expect(latest!.connectionPhase).toBe("disconnecting"));
    await act(async () => {
      await latest!.requestConnectionMode("tunnel");
    });
    expect(latest!.pendingConnectionMode).toBeNull();
    expect(saveSpy).not.toHaveBeenCalled();
    expect(connectSpy).not.toHaveBeenCalled();
  });

  it("cancel leaves config and connection untouched", async () => {
    await mount("connected");
    const saveSpy = vi.spyOn(api, "saveConfig");
    const connectSpy = vi.spyOn(api, "connect");
    await act(async () => {
      await latest!.requestConnectionMode("tunnel");
    });
    act(() => latest!.cancelConnectionMode());
    expect(latest!.pendingConnectionMode).toBeNull();
    expect(saveSpy).not.toHaveBeenCalled();
    expect(connectSpy).not.toHaveBeenCalled();
  });

  it("while idle: persists immediately without Connect or confirm", async () => {
    await mount("configured-offline");
    const connectSpy = vi.spyOn(api, "connect");
    await act(async () => {
      await latest!.requestConnectionMode("tunnel");
    });
    expect(latest!.pendingConnectionMode).toBeNull();
    expect(connectSpy).not.toHaveBeenCalled();
    expect((await api.getConfig()).connection_mode).toBe("tunnel");
  });

  it("saves tunnel settings from the draft and rejects invalid ones", async () => {
    await mount("configured-offline");
    const saveSpy = vi.spyOn(api, "saveConfig");
    await act(async () => {
      latest!.setTunnelDraft({ ...latest!.tunnelDraft, mtu: 100 });
    });
    await act(async () => {
      await latest!.handleSaveTunnel();
    });
    expect(saveSpy).not.toHaveBeenCalled();

    await act(async () => {
      latest!.setTunnelDraft({ ...latest!.tunnelDraft, mtu: 1400, ipv6: true });
    });
    await act(async () => {
      await latest!.handleSaveTunnel();
    });
    expect(saveSpy).toHaveBeenCalledTimes(1);
    const saved = await api.getConfig();
    expect(saved.tunnel).toMatchObject({ mtu: 1400, ipv6: true });
  });
});
