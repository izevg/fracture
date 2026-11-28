import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ConnectionPhase } from "@/shared/connection/phase";

import {
  useConnectionController,
  type ConnectionActionContext,
  type UseConnectionControllerOptions,
} from "@/features/connection/useConnectionController";

let latest: ReturnType<typeof useConnectionController> | null = null;

function Probe(props: UseConnectionControllerOptions) {
  latest = useConnectionController(props);
  return null;
}

function deferred() {
  let resolve: () => void = () => {};
  const promise = new Promise<void>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

describe("useConnectionController", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    latest = null;
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  function render(phase: ConnectionPhase, opts: Partial<UseConnectionControllerOptions> = {}) {
    act(() => {
      root.render(
        <Probe
          phase={phase}
          start={opts.start ?? (async () => {})}
          stop={opts.stop ?? (async () => {})}
          proxyEnabled={opts.proxyEnabled}
          onError={opts.onError}
        />,
      );
    });
  }

  it("idle toggle starts and sets a preparing overlay until settled", async () => {
    const gate = deferred();
    const start = vi.fn(() => gate.promise);
    render("idle", { start });
    let pending: Promise<void> = Promise.resolve();
    await act(async () => {
      pending = latest!.toggle();
    });
    expect(start).toHaveBeenCalledTimes(1);
    expect(latest?.displayPhase).toBe("preparing");
    expect(latest?.connectionBusy).toBe(true);
    await act(async () => {
      gate.resolve();
      await pending;
    });
    expect(latest?.overlay).toBeNull();
    expect(latest?.connectionBusy).toBe(false);
  });

  it("never turns off a connection that became active while a start-only retry awaited", async () => {
    const start = vi.fn(async () => {});
    const stop = vi.fn(async () => {});
    render("idle", { start, stop });
    const delayedRetry = latest?.startIfIdle;
    render("connected", { start, stop });

    await act(async () => { await delayedRetry?.(); });

    expect(start).not.toHaveBeenCalled();
    expect(stop).not.toHaveBeenCalled();
    expect(latest?.displayPhase).toBe("connected");
  });

  it("Stop during start supersedes it: start side effects see isCurrent() === false", async () => {
    const gate = deferred();
    let startCtx: ConnectionActionContext | null = null;
    const start = vi.fn(async (ctx: ConnectionActionContext) => {
      startCtx = ctx;
      await gate.promise;
    });
    const stop = vi.fn(async () => {});
    render("idle", { start, stop });
    let startPending: Promise<void> = Promise.resolve();
    await act(async () => {
      startPending = latest!.toggle();
    });
    expect(startCtx!.isCurrent()).toBe(true);

    // Service now reports connecting → Stop is enabled; user presses it.
    render("connecting", { start, stop });
    expect(latest?.policy).toEqual({ disabled: false, intent: "stop" });
    await act(async () => {
      await latest!.toggle();
    });
    expect(stop).toHaveBeenCalledTimes(1);
    expect(startCtx!.isCurrent()).toBe(false);

    await act(async () => {
      gate.resolve();
      await startPending;
    });
    // The superseded start's finally must not clear the newer state.
    expect(latest?.connectionBusy).toBe(false);
  });

  it("a start rejected after Stop supersedes it does not call onError", async () => {
    let rejectStart: (e: Error) => void = () => {};
    const start = vi.fn(
      () =>
        new Promise<void>((_, reject) => {
          rejectStart = reject;
        }),
    );
    const onError = vi.fn();
    render("idle", { start, onError });
    let startPending: Promise<void> = Promise.resolve();
    await act(async () => {
      startPending = latest!.toggle();
    });
    render("connecting", { start, onError });
    await act(async () => {
      await latest!.toggle();
    });
    await act(async () => {
      rejectStart(new Error("cancelled"));
      await startPending;
    });
    expect(onError).not.toHaveBeenCalled();
  });

  it("Stop is allowed during reconnecting (auto-restart)", async () => {
    const stop = vi.fn(async () => {});
    render("reconnecting", { stop, proxyEnabled: true });
    await act(async () => {
      await latest!.toggle();
    });
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("disconnecting disables the toggle", async () => {
    const stop = vi.fn(async () => {});
    const start = vi.fn(async () => {});
    render("disconnecting", { stop, start });
    await act(async () => {
      await latest!.toggle();
    });
    expect(stop).not.toHaveBeenCalled();
    expect(start).not.toHaveBeenCalled();
  });

  it("reports errors via onError and clears the overlay", async () => {
    const onError = vi.fn();
    render("idle", {
      start: async () => {
        throw new Error("nope");
      },
      onError,
    });
    await act(async () => {
      await latest!.toggle();
    });
    expect(onError).toHaveBeenCalledTimes(1);
    expect(latest?.overlay).toBeNull();
  });

  it("restart runs stop then start under an overlay", async () => {
    const order: string[] = [];
    const stopGate = deferred();
    const stop = vi.fn(async () => {
      order.push("stop");
      await stopGate.promise;
    });
    const start = vi.fn(async () => {
      order.push("start");
    });
    render("connected", { start, stop });
    let pending: Promise<boolean> = Promise.resolve(false);
    await act(async () => {
      pending = latest!.restart();
    });
    expect(latest?.displayPhase).toBe("disconnecting");
    let result = false;
    await act(async () => {
      stopGate.resolve();
      result = await pending;
    });
    expect(result).toBe(true);
    expect(order).toEqual(["stop", "start"]);
    expect(latest?.connectionBusy).toBe(false);
    expect(latest?.overlay).toBeNull();
  });

  it("toggle during restart's stop is a no-op; during its start it supersedes", async () => {
    const stopGate = deferred();
    const startGate = deferred();
    const stop = vi.fn(() => stopGate.promise);
    let startCtx: ConnectionActionContext | null = null;
    const start = vi.fn((ctx: ConnectionActionContext) => {
      startCtx = ctx;
      return startGate.promise;
    });
    render("connected", { start, stop });
    let pending: Promise<boolean> = Promise.resolve(false);
    await act(async () => {
      pending = latest!.restart();
    });
    await act(async () => {
      await latest!.toggle(); // disconnecting: toggle disabled
    });
    expect(stop).toHaveBeenCalledTimes(1);
    await act(async () => {
      stopGate.resolve();
      await Promise.resolve();
    });
    expect(start).toHaveBeenCalledTimes(1);
    render("idle", { start, stop }); // service reports stopped
    expect(latest?.displayPhase).toBe("preparing");
    await act(async () => {
      void latest!.toggle(); // Stop supersedes the start
    });
    expect(startCtx!.isCurrent()).toBe(false);
    await act(async () => {
      startGate.resolve();
      await pending;
    });
  });

  it("restart is refused when disconnected or busy", async () => {
    const start = vi.fn(async () => {});
    const stop = vi.fn(async () => {});
    render("idle", { start, stop });
    let r = true;
    await act(async () => {
      r = await latest!.restart();
    });
    expect(r).toBe(false);
    expect(stop).not.toHaveBeenCalled();
    expect(start).not.toHaveBeenCalled();

    const gate = deferred();
    render("connected", { start, stop: vi.fn(() => gate.promise) });
    await act(async () => {
      void latest!.restart();
    });
    await act(async () => {
      r = await latest!.restart();
    });
    expect(r).toBe(false);
    await act(async () => {
      gate.resolve();
    });
  });
});
