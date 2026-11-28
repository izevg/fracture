import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const reload = vi.fn();

vi.mock("sonner", () => ({
  toast: {
    error: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
  },
}));

const resetLogStream = vi.fn();
const resetMetricsStream = vi.fn();

vi.mock("@/features/telemetry", async () => {
  const actual = await vi.importActual<typeof import("@/features/telemetry")>(
    "@/features/telemetry",
  );
  return {
    ...actual,
    resetLogStream: (...args: unknown[]) => resetLogStream(...args),
    resetMetricsStream: (...args: unknown[]) => resetMetricsStream(...args),
  };
});

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return {
    ...m,
    isTauriRuntime: () => true,
  };
});

import * as api from "@/shared/ipc/tauri";
import { __resetMockState, emitMockEvent } from "@/shared/ipc/mock";

import { useDesktopApp } from "@/platforms/desktop/useDesktopApp";

function Probe() {
  useDesktopApp();
  return null;
}

async function mountAndSettle(root: Root) {
  await act(async () => {
    root.render(<Probe />);
  });
  await act(async () => {
    await vi.runOnlyPendingTimersAsync();
  });
}

describe("useDesktopApp system-did-wake", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    vi.useFakeTimers();
    localStorage.clear();
    __resetMockState("connected");
    resetLogStream.mockClear();
    resetMetricsStream.mockClear();
    reload.mockReset();
    vi.stubGlobal("location", { ...window.location, reload });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("wake refreshes status and resets streams; rAF paint skips reload", async () => {
    // Arrange
    await mountAndSettle(root);
    resetLogStream.mockClear();
    resetMetricsStream.mockClear();
    reload.mockClear();

    // Act — emit wake; rAF fires (jsdom/requestAnimationFrame via fake timers)
    await act(async () => {
      emitMockEvent("system-did-wake", undefined);
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(0);
    });

    // Assert soft recovery
    expect(resetLogStream).toHaveBeenCalled();
    expect(resetMetricsStream).toHaveBeenCalled();

    // Act — paint window elapsed
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });

    // Assert — falsifies always-reload (destructive)
    expect(reload).not.toHaveBeenCalled();
  });

  it("wake does not reload when rAF is throttled but soft recovery succeeds", async () => {
    // Arrange — freeze rAF (simulates background tab / busy main thread)
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation(() => 1);

    await mountAndSettle(root);
    reload.mockClear();
    expect(document.visibilityState).toBe("visible");

    // Act — recovery succeeds via mock IPC; rAF never paints
    await act(async () => {
      emitMockEvent("system-did-wake", undefined);
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(2_000);
    });

    // Assert — falsifies reload-on-rAF-throttle alone
    expect(reload).not.toHaveBeenCalled();

    rafSpy.mockRestore();
  });

  it("wake reloads when rAF never paints and recovery fails", async () => {
    // Arrange — freeze rAF + fail status refresh after bootstrap
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation(() => 1);

    await mountAndSettle(root);
    reload.mockClear();
    vi.spyOn(api, "getStatus").mockRejectedValue(new Error("ipc hung"));

    // Act
    await act(async () => {
      emitMockEvent("system-did-wake", undefined);
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(2_000);
    });

    // Assert — falsifies missing failed-recovery reload path
    expect(reload).toHaveBeenCalledTimes(1);

    rafSpy.mockRestore();
  });

  it("wake does not reload when recovery fails but rAF paints", async () => {
    // Arrange
    await mountAndSettle(root);
    reload.mockClear();
    vi.spyOn(api, "getStatus").mockRejectedValue(new Error("ipc hung"));

    // Act — rAF still fires under fake timers
    await act(async () => {
      emitMockEvent("system-did-wake", undefined);
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });

    // Assert — paint alone cancels destructive reload
    expect(reload).not.toHaveBeenCalled();
  });
});
