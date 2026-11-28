import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  addPluginListener: vi.fn(),
  invoke: (...args: unknown[]) => invoke(...args),
  isTauri: () => true,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

import { connect, startAndroidVpn } from "../tauri";

describe("connect()", () => {
  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
  });

  it("invokes the argument-less tray `connect` command (service follows the saved mode)", async () => {
    await connect();
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("connect");
  });

  it.each([false, true])("passes explicit desktop fallback consent %s", async (allowRelayFallback) => {
    await connect(allowRelayFallback);

    expect(invoke).toHaveBeenCalledExactlyOnceWith("connect", { allowRelayFallback });
  });

  it("keeps an omitted Android fallback argument compatible", async () => {
    await startAndroidVpn();

    expect(invoke).toHaveBeenCalledExactlyOnceWith("start_android_vpn");
  });

  it.each([false, true])("passes explicit Android fallback consent %s", async (allowRelayFallback) => {
    await startAndroidVpn(allowRelayFallback);

    expect(invoke).toHaveBeenCalledExactlyOnceWith("start_android_vpn", { allowRelayFallback });
  });
});
