import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";

import {
  __isMetricsStreamPollingForTests,
  METRICS_STREAM_POLL_TIMEOUT_MS,
  SEQ_REGRESSION_GAP_MS,
  MOBILE_PUSH_FALLBACK_POLL_MS,
  resetMetricsStream,
  __resetMetricsStoreForTests,
  useMetricsStream,
} from "@/features/telemetry/useMetricsStream";
import type { RuntimeMetricsSnapshot } from "@/types";

vi.mock("@/shared/platform/appForeground", () => ({
  isAppForeground: () => true,
  subscribeAppForeground: () => () => {},
}));

const getMetrics = vi.fn();
const getAndroidVpnMetrics = vi.fn();
const onAndroidVpnMetrics = vi.fn();
const getAndroidVpnMetricsHistory = vi.fn();

vi.mock("@/shared/ipc/tauri", () => ({
  getMetrics: (...args: unknown[]) => getMetrics(...args),
  getAndroidVpnMetrics: (...args: unknown[]) => getAndroidVpnMetrics(...args),
  onAndroidVpnMetrics: (...args: unknown[]) => onAndroidVpnMetrics(...args),
  getAndroidVpnMetricsHistory: (...args: unknown[]) =>
    getAndroidVpnMetricsHistory(...args),
}));

function Probe() {
  useMetricsStream({
    platform: "desktop",
    connected: true,
    enabled: true,
    pollIntervalMs: 60_000,
  });
  return null;
}

function SnapshotProbe() {
  const { snapshot, history } = useMetricsStream({
    platform: "desktop",
    connected: true,
    enabled: true,
    pollIntervalMs: 60_000,
  });
  return (
    <div>
      <span data-testid="sampled-at">{snapshot?.sampled_at ?? "none"}</span>
      <span data-testid="history-len">{history.length}</span>
    </div>
  );
}

function fakeSnapshot(sampledAt: number): RuntimeMetricsSnapshot {
  return {
    rx_bytes_total: 100,
    tx_bytes_total: 50,
    ping_ms: 12,
    rx_bps: 1_000,
    tx_bps: 500,
    sampled_at: sampledAt,
    source: "xray_stats",
    stale: false,
  };
}

describe("useMetricsStream poll timeout", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    vi.useFakeTimers();
    resetMetricsStream();
    __resetMetricsStoreForTests();
    getMetrics.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    resetMetricsStream();
    vi.useRealTimers();
  });

  it("clears polling flag after hung metrics invoke times out", async () => {
    // Arrange
    getMetrics.mockReturnValue(new Promise(() => {}));

    await act(async () => {
      root.render(<Probe />);
    });
    expect(__isMetricsStreamPollingForTests()).toBe(true);

    // Act
    await act(async () => {
      await vi.advanceTimersByTimeAsync(METRICS_STREAM_POLL_TIMEOUT_MS + 1);
    });

    // Assert — falsifies sticky deadlock
    expect(__isMetricsStreamPollingForTests()).toBe(false);
  });

  it("does not apply snapshot/history from late resolve after abort/timeout", async () => {
    // Arrange — deferred invoke that outlives the poll timeout
    let resolveDeferred!: (value: RuntimeMetricsSnapshot) => void;
    getMetrics.mockReturnValue(
      new Promise<RuntimeMetricsSnapshot>((resolve) => {
        resolveDeferred = resolve;
      }),
    );

    await act(async () => {
      root.render(<SnapshotProbe />);
    });
    expect(
      container.querySelector("[data-testid='sampled-at']")?.textContent,
    ).toBe("none");
    expect(
      container.querySelector("[data-testid='history-len']")?.textContent,
    ).toBe("0");
    expect(__isMetricsStreamPollingForTests()).toBe(true);

    // Act — timeout aborts the poll, then the orphaned invoke resolves late
    await act(async () => {
      await vi.advanceTimersByTimeAsync(METRICS_STREAM_POLL_TIMEOUT_MS + 1);
    });
    expect(__isMetricsStreamPollingForTests()).toBe(false);

    await act(async () => {
      resolveDeferred(fakeSnapshot(1_700_000_000_000));
    });

    // Assert — late resolve must not corrupt snapshot/history
    expect(
      container.querySelector("[data-testid='sampled-at']")?.textContent,
    ).toBe("none");
    expect(
      container.querySelector("[data-testid='history-len']")?.textContent,
    ).toBe("0");
  });
});

function MobileSnapshotProbe() {
  const { snapshot, history } = useMetricsStream({
    platform: "mobile",
    connected: true,
    enabled: true,
    pollIntervalMs: 60_000,
  });
  return (
    <div>
      <span data-testid="sampled-at">{snapshot?.sampled_at ?? "none"}</span>
      <span data-testid="source">{snapshot?.source ?? "none"}</span>
      <span data-testid="history-len">{history.length}</span>
    </div>
  );
}

describe("useMetricsStream android push", () => {
  let container: HTMLDivElement;
  let root: Root;
  let warnSpy: MockInstance<typeof console.warn>;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    vi.useFakeTimers();
    resetMetricsStream();
    __resetMetricsStoreForTests();
    getMetrics.mockReset();
    getAndroidVpnMetrics.mockReset();
    onAndroidVpnMetrics.mockReset();
    getAndroidVpnMetricsHistory.mockReset();
    getAndroidVpnMetricsHistory.mockRejectedValue(new Error("not available"));
    warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    resetMetricsStream();
    warnSpy.mockRestore();
    vi.useRealTimers();
  });

  it("applies vpnMetricsSample push without 3s poll", async () => {
    getAndroidVpnMetrics.mockResolvedValue(fakeSnapshot(1_700_000_000_111));
    onAndroidVpnMetrics.mockImplementation(
      async (handler: (sample: RuntimeMetricsSnapshot) => void) => {
        handler(fakeSnapshot(1_700_000_000_222));
        return () => {};
      },
    );

    await act(async () => {
      root.render(<MobileSnapshotProbe />);
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(
      container.querySelector("[data-testid='sampled-at']")?.textContent,
    ).toBe("1700000000222");
    expect(getMetrics).not.toHaveBeenCalled();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3_000);
    });
    expect(getAndroidVpnMetrics).toHaveBeenCalledTimes(1);
  });

  it("falls back to 10s poll and logs [fracture] when listener fails", async () => {
    onAndroidVpnMetrics.mockRejectedValue(new Error("ACL denied"));
    getAndroidVpnMetrics.mockResolvedValue(fakeSnapshot(1_700_000_000_333));

    await act(async () => {
      root.render(<MobileSnapshotProbe />);
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(warnSpy).toHaveBeenCalled();
    const warned = warnSpy.mock.calls.some((call) =>
      String(call[0]).includes("[fracture]"),
    );
    expect(warned).toBe(true);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(MOBILE_PUSH_FALLBACK_POLL_MS);
    });
    expect(getAndroidVpnMetrics.mock.calls.length).toBeGreaterThanOrEqual(1);
    expect(
      container.querySelector("[data-testid='sampled-at']")?.textContent,
    ).toBe("1700000000333");
  });
});

function MobileToggleProbe({ connected }: { connected: boolean }) {
  const { snapshot, history } = useMetricsStream({
    platform: "mobile",
    connected,
    enabled: true,
    pollIntervalMs: 60_000,
  });
  return (
    <div>
      <span data-testid="sampled-at">{snapshot?.sampled_at ?? "none"}</span>
      <span data-testid="history-len">{history.length}</span>
    </div>
  );
}

describe("useMetricsStream android lifecycle", () => {
  let container: HTMLDivElement;
  let root: Root;
  let warnSpy: MockInstance<typeof console.warn>;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    vi.useFakeTimers();
    resetMetricsStream();
    __resetMetricsStoreForTests();
    getAndroidVpnMetrics.mockReset();
    onAndroidVpnMetrics.mockReset();
    getAndroidVpnMetricsHistory.mockReset();
    getAndroidVpnMetricsHistory.mockResolvedValue([]);
    warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    resetMetricsStream();
    warnSpy.mockRestore();
    vi.useRealTimers();
  });

  it("stop -> start with the same session id and seq reset resumes", async () => {
    let push: ((sample: RuntimeMetricsSnapshot) => void) | null = null;
    onAndroidVpnMetrics.mockImplementation(
      async (handler: (sample: RuntimeMetricsSnapshot) => void) => {
        push = handler;
        return () => {};
      },
    );

    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    act(() => {
      push?.(sampleWithSession(1_700_000_000_100, "sess-a", 50));
    });
    expect(
      container.querySelector("[data-testid='sampled-at']")?.textContent,
    ).toBe("1700000000100");

    await act(async () => {
      root.render(<MobileToggleProbe connected={false} />);
    });
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    // Same session id (legacy sampler), seq restarted at 1, later in time.
    act(() => {
      push?.(sampleWithSession(1_700_000_000_200, "sess-a", 1));
    });
    expect(
      container.querySelector("[data-testid='sampled-at']")?.textContent,
    ).toBe("1700000000200");
  });

  it("treats same-session seq regression after a long gap as a new session", async () => {
    let push: ((sample: RuntimeMetricsSnapshot) => void) | null = null;
    onAndroidVpnMetrics.mockImplementation(
      async (handler: (sample: RuntimeMetricsSnapshot) => void) => {
        push = handler;
        return () => {};
      },
    );
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    act(() => {
      push?.(sampleWithSession(1_700_000_000_000, "sess-a", 90));
    });
    act(() => {
      push?.(sampleWithSession(1_700_000_000_000 + SEQ_REGRESSION_GAP_MS + 1, "sess-a", 2));
    });
    expect(
      container.querySelector("[data-testid='history-len']")?.textContent,
    ).toBe("1");
    expect(
      container.querySelector("[data-testid='sampled-at']")?.textContent,
    ).toBe(String(1_700_000_000_000 + SEQ_REGRESSION_GAP_MS + 1));
  });

  it("late listener registration after stop is unregistered, exactly one stays", async () => {
    const resolvers: Array<(unlisten: () => void) => void> = [];
    const unlistens: Array<ReturnType<typeof vi.fn>> = [];
    onAndroidVpnMetrics.mockImplementation(
      () =>
        new Promise<() => void>((resolve) => {
          resolvers.push(resolve);
        }),
    );

    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(resolvers).toHaveLength(1);

    // Flap: stop, start again while the first registration is still pending.
    await act(async () => {
      root.render(<MobileToggleProbe connected={false} />);
    });
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(resolvers).toHaveLength(2);

    for (const resolve of resolvers) {
      const unlisten = vi.fn();
      unlistens.push(unlisten);
      await act(async () => {
        resolve(unlisten);
        await Promise.resolve();
      });
    }
    expect(unlistens[0]).toHaveBeenCalledTimes(1);
    expect(unlistens[1]).not.toHaveBeenCalled();
  });

  it("does not start polling when registration fails after unsubscribe", async () => {
    let reject: ((error: Error) => void) | null = null;
    onAndroidVpnMetrics.mockImplementation(
      () =>
        new Promise<() => void>((_, rej) => {
          reject = rej;
        }),
    );
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    await act(async () => {
      root.render(<MobileToggleProbe connected={false} />);
    });
    getAndroidVpnMetrics.mockReset();
    await act(async () => {
      reject?.(new Error("late failure"));
      await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(MOBILE_PUSH_FALLBACK_POLL_MS * 2);
    });
    expect(getAndroidVpnMetrics).not.toHaveBeenCalled();
  });

  it("seeds the chart from the plugin history ring on mount", async () => {
    getAndroidVpnMetricsHistory.mockResolvedValue([
      sampleWithSession(1_700_000_000_001, "sess-a", 1),
      sampleWithSession(1_700_000_000_002, "sess-a", 2),
      sampleWithSession(1_700_000_000_003, "sess-a", 3),
    ]);
    onAndroidVpnMetrics.mockResolvedValue(() => {});

    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(
      container.querySelector("[data-testid='history-len']")?.textContent,
    ).toBe("3");
    expect(getAndroidVpnMetrics).not.toHaveBeenCalled();
  });

  const len = () =>
    container.querySelector("[data-testid='history-len']")?.textContent;
  const sampledAt = () =>
    container.querySelector("[data-testid='sampled-at']")?.textContent;

  function capturePush() {
    const ref: { push: ((sample: RuntimeMetricsSnapshot) => void) | null } = {
      push: null,
    };
    onAndroidVpnMetrics.mockImplementation(
      async (handler: (sample: RuntimeMetricsSnapshot) => void) => {
        ref.push = handler;
        return () => {};
      },
    );
    return ref;
  }

  it("stop -> new session id restarts history at one point", async () => {
    const ref = capturePush();
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    act(() => {
      ref.push?.(sampleWithSession(1_700_000_000_001, "sess-a", 1));
      ref.push?.(sampleWithSession(1_700_000_001_001, "sess-a", 2));
      ref.push?.(sampleWithSession(1_700_000_002_001, "sess-a", 3));
    });
    expect(len()).toBe("3");

    await act(async () => {
      root.render(<MobileToggleProbe connected={false} />);
    });
    // Disconnect clears previous session telemetry so stale values never linger.
    expect(len()).toBe("0");
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    act(() => {
      ref.push?.(sampleWithSession(1_700_000_003_001, "sess-b", 1));
    });
    expect(len()).toBe("1");
    expect(sampledAt()).toBe("1700000003001");
  });

  it("stop -> start resets history even when the new sample is older in time", async () => {
    const ref = capturePush();
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    act(() => {
      ref.push?.(sampleWithSession(1_700_000_005_000, "sess-a", 9));
    });
    await act(async () => {
      root.render(<MobileToggleProbe connected={false} />);
    });
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    act(() => {
      ref.push?.(sampleWithSession(1_700_000_004_000, "sess-b", 1));
    });
    expect(len()).toBe("1");
    expect(sampledAt()).toBe("1700000004000");
  });

  it("history seed resolving after stop is dropped", async () => {
    let resolveHistory: ((samples: unknown[]) => void) | null = null;
    getAndroidVpnMetricsHistory.mockImplementation(
      () =>
        new Promise<unknown[]>((resolve) => {
          resolveHistory = resolve;
        }),
    );
    onAndroidVpnMetrics.mockResolvedValue(() => {});
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      root.render(<MobileToggleProbe connected={false} />);
    });
    await act(async () => {
      resolveHistory?.([
        sampleWithSession(1_700_000_000_001, "stale", 1),
        sampleWithSession(1_700_000_000_002, "stale", 2),
      ]);
      await Promise.resolve();
    });
    expect(len()).toBe("0");
    expect(sampledAt()).toBe("none");
  });

  it("snapshot fallback seed resolving after stop is dropped", async () => {
    let resolveSnapshot: ((s: unknown) => void) | null = null;
    getAndroidVpnMetricsHistory.mockRejectedValue(new Error("unavailable"));
    getAndroidVpnMetrics.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveSnapshot = resolve;
        }),
    );
    onAndroidVpnMetrics.mockResolvedValue(() => {});
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    await act(async () => {
      root.render(<MobileToggleProbe connected={false} />);
    });
    await act(async () => {
      resolveSnapshot?.(sampleWithSession(1_700_000_000_001, "stale", 1));
      await Promise.resolve();
    });
    expect(sampledAt()).toBe("none");
  });

  it("tagged history seed sets the session: same-session seq regression is rejected", async () => {
    getAndroidVpnMetricsHistory.mockResolvedValue([
      sampleWithSession(1_700_000_000_001, "sess-a", 1),
      sampleWithSession(1_700_000_000_002, "sess-a", 2),
      sampleWithSession(1_700_000_000_003, "sess-a", 3),
    ]);
    const ref = capturePush();
    await act(async () => {
      root.render(<MobileToggleProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(len()).toBe("3");
    // Within the gap window: seq 2 after seq 3 of the same session is stale.
    act(() => {
      ref.push?.(sampleWithSession(1_700_000_000_004, "sess-a", 2));
    });
    expect(len()).toBe("3");
    expect(sampledAt()).toBe("1700000000003");
  });

  it("history-unavailable warning is logged once per app session", async () => {
    getAndroidVpnMetricsHistory.mockRejectedValue(new Error("nope"));
    getAndroidVpnMetrics.mockResolvedValue(fakeSnapshot(1_700_000_000_001));
    onAndroidVpnMetrics.mockResolvedValue(() => {});
    for (let i = 0; i < 2; i += 1) {
      await act(async () => {
        root.render(<MobileToggleProbe connected />);
      });
      await act(async () => {
        await Promise.resolve();
      });
      await act(async () => {
        root.render(<MobileToggleProbe connected={false} />);
      });
    }
    const historyWarns = warnSpy.mock.calls.filter((call) =>
      String(call[0]).includes("history unavailable"),
    );
    expect(historyWarns).toHaveLength(1);
  });
});

function sampleWithSession(
  sampledAt: number,
  sessionId: string,
  seq: number,
): RuntimeMetricsSnapshot & { session_id: string; seq: number } {
  return {
    ...fakeSnapshot(sampledAt),
    session_id: sessionId,
    seq,
  };
}

function ConnectedProbe({ connected }: { connected: boolean }) {
  const { history } = useMetricsStream({
    platform: "desktop",
    connected,
    enabled: true,
    pollIntervalMs: 60_000,
  });
  return <span data-testid="history-len">{history.length}</span>;
}

describe("useMetricsStream session reset", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    vi.useFakeTimers();
    resetMetricsStream();
    __resetMetricsStoreForTests();
    getMetrics.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    resetMetricsStream();
    __resetMetricsStoreForTests();
    vi.useRealTimers();
  });

  it("stop restarts history on the next sample; a new session_id also resets", async () => {
    getMetrics
      .mockResolvedValueOnce(sampleWithSession(1_700_000_000_001, "sess-a", 1))
      .mockResolvedValueOnce(sampleWithSession(1_700_000_000_002, "sess-a", 2))
      .mockResolvedValueOnce(sampleWithSession(1_700_000_000_003, "sess-b", 1));

    await act(async () => {
      root.render(<ConnectedProbe connected />);
    });
    expect(container.querySelector("[data-testid='history-len']")?.textContent).toBe("1");

    await act(async () => {
      root.render(<ConnectedProbe connected={false} />);
    });
    expect(container.querySelector("[data-testid='history-len']")?.textContent).toBe("0");

    await act(async () => {
      root.render(<ConnectedProbe connected />);
    });
    await act(async () => {
      await Promise.resolve();
    });
    // Stop armed a reset: the first sample after restart replaces old history.
    expect(container.querySelector("[data-testid='history-len']")?.textContent).toBe("1");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(container.querySelector("[data-testid='history-len']")?.textContent).toBe("1");
  });

  it("a poll resolving after stop is not committed", async () => {
    let resolvePoll: ((s: unknown) => void) | null = null;
    getMetrics.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolvePoll = resolve;
        }),
    );
    await act(async () => {
      root.render(<ConnectedProbe connected />);
    });
    await act(async () => {
      root.render(<ConnectedProbe connected={false} />);
    });
    await act(async () => {
      resolvePoll?.(sampleWithSession(1_700_000_000_001, "sess-a", 1));
      await Promise.resolve();
    });
    expect(container.querySelector("[data-testid='history-len']")?.textContent).toBe("0");
  });

  it("drops stale seq samples", async () => {
    getMetrics
      .mockResolvedValueOnce(sampleWithSession(1_700_000_000_010, "sess-a", 4))
      .mockResolvedValueOnce(sampleWithSession(1_700_000_000_011, "sess-a", 3));

    await act(async () => {
      root.render(<ConnectedProbe connected />);
    });
    expect(container.querySelector("[data-testid='history-len']")?.textContent).toBe("1");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(container.querySelector("[data-testid='history-len']")?.textContent).toBe("1");
  });
});
