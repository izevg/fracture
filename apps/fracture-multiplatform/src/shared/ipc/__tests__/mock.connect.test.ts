import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  __resetMockState,
  __setMockSupportedModes,
  connect,
  getConfig,
  getStatus,
  listenStatusUpdated,
  saveConfig,
} from "../mock";

describe("mock connect() follows the saved mode", () => {
  afterEach(() => {
    __resetMockState("configured-offline"); // stops the metrics pump
    vi.useRealTimers();
  });

  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.clear();
    __resetMockState("configured-offline");
  });

  it("rejects with kind unsupported when the saved mode is outside supported_modes", async () => {
    const config = await getConfig();
    await saveConfig({ ...config, connection_mode: "tunnel" });
    __setMockSupportedModes(["proxy"]);
    const events: unknown[] = [];
    await listenStatusUpdated((view) => events.push(view));

    await expect(connect()).rejects.toMatchObject({
      kind: "unsupported",
      code: "connect.mode_unsupported_on_platform",
    });
    expect(events).toHaveLength(0);
    expect((await getConfig()).connection_mode).toBe("tunnel");
  });

  it("exposes supported_modes in status and refuses to save an unsupported mode", async () => {
    __setMockSupportedModes(["proxy"]);
    expect((await getStatus()).snapshot.supported_modes).toEqual(["proxy"]);
    const config = await getConfig();
    await expect(saveConfig({ ...config, connection_mode: "tunnel" })).rejects.toMatchObject({
      kind: "unsupported",
    });
    expect((await getConfig()).connection_mode).not.toBe("tunnel");
  });

  it("saves other fields when the unsupported mode is unchanged", async () => {
    const config = await getConfig();
    await saveConfig({ ...config, connection_mode: "tunnel" });
    __setMockSupportedModes(["proxy"]);
    const current = await getConfig();
    await saveConfig({ ...current, local_port: current.local_port + 1 });
    const after = await getConfig();
    expect(after.connection_mode).toBe("tunnel");
    expect(after.local_port).toBe(current.local_port + 1);
  });

  it("starts the saved mode through transitional states", async () => {
    const config = await getConfig();
    await saveConfig({ ...config, connection_mode: "tunnel" });
    const phases: (string | undefined)[] = [];
    await listenStatusUpdated((view) => phases.push(view.snapshot.mode));
    const pending = connect();
    await vi.advanceTimersByTimeAsync(5_000);
    await pending;
    expect(phases.length).toBeGreaterThan(1);
    expect((await getStatus()).snapshot.mode).toBe("tunnel");
  });
});
