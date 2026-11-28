import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { LogEvent } from "@/types";

import {
  __isLogStreamPollingForTests,
  LOG_STREAM_POLL_TIMEOUT_MS,
  mergeLogEvents,
  resetLogStream,
  useLogStream,
} from "@/features/telemetry/useLogStream";

vi.mock("@/shared/platform/appForeground", () => ({
  isAppForeground: () => true,
  subscribeAppForeground: () => () => {},
}));

const tailLogs = vi.fn();

vi.mock("@/shared/ipc/tauri", () => ({
  tailLogs: (...args: unknown[]) => tailLogs(...args),
  getAndroidVpnLogs: vi.fn(),
}));

function event(id: number, message: string): LogEvent {
  return {
    id,
    timestamp_ms: id * 1000,
    level: "info",
    source: "service",
    message,
  };
}

function Probe() {
  useLogStream({ platform: "desktop", enabled: true, pollIntervalMs: 60_000 });
  return null;
}

function EventsProbe() {
  const { events } = useLogStream({
    platform: "desktop",
    enabled: true,
    pollIntervalMs: 60_000,
  });
  return <div data-testid="event-count">{events.length}</div>;
}

describe("mergeLogEvents", () => {
  it("deduplicates by id and keeps latest payload", () => {
    const merged = mergeLogEvents(
      [event(1, "first"), event(2, "old-second")],
      [event(2, "new-second"), event(3, "third")],
      10,
    );

    expect(merged).toHaveLength(3);
    expect(merged[1].message).toBe("new-second");
    expect(merged.map((item) => item.id)).toEqual([1, 2, 3]);
  });

  it("keeps bounded tail when maxEvents is exceeded", () => {
    const merged = mergeLogEvents(
      [event(1, "one"), event(2, "two"), event(3, "three")],
      [event(4, "four"), event(5, "five")],
      3,
    );

    expect(merged.map((item) => item.id)).toEqual([3, 4, 5]);
  });
});

describe("useLogStream poll timeout", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    vi.useFakeTimers();
    resetLogStream();
    tailLogs.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    resetLogStream();
    vi.useRealTimers();
  });

  it("clears polling flag after hung invoke times out", async () => {
    // Arrange — invoke never resolves
    tailLogs.mockReturnValue(new Promise(() => {}));

    await act(async () => {
      root.render(<Probe />);
    });

    expect(__isLogStreamPollingForTests()).toBe(true);

    // Act — advance past poll timeout
    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOG_STREAM_POLL_TIMEOUT_MS + 1);
    });

    // Assert — falsifies sticky deadlock (flag stuck true forever)
    expect(__isLogStreamPollingForTests()).toBe(false);
  });

  it("ignores late resolve after timeout abort (no events / cursor advance)", async () => {
    // Arrange — deferred invoke that can resolve after abort
    let resolveTail!: (value: {
      events: LogEvent[];
      next_cursor: number | null;
    }) => void;
    tailLogs.mockReturnValue(
      new Promise((resolve) => {
        resolveTail = resolve;
      }),
    );

    await act(async () => {
      root.render(<EventsProbe />);
    });

    // Act — timeout aborts, then orphaned invoke resolves late
    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOG_STREAM_POLL_TIMEOUT_MS + 1);
    });
    expect(__isLogStreamPollingForTests()).toBe(false);

    await act(async () => {
      resolveTail({
        events: [event(42, "late-after-abort")],
        next_cursor: 42,
      });
      await Promise.resolve();
      await Promise.resolve();
    });

    // Assert — late payload must not corrupt stream state
    expect(container.querySelector("[data-testid='event-count']")?.textContent).toBe(
      "0",
    );

    // Subsequent poll must not use a cursor advanced by the late resolve
    const callsAfterTimeout = tailLogs.mock.calls.length;
    tailLogs.mockResolvedValue({ events: [], next_cursor: null });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(tailLogs.mock.calls.length).toBeGreaterThan(callsAfterTimeout);
    const lastArgs = tailLogs.mock.calls.at(-1)?.[0] as { afterId: number | null };
    expect(lastArgs.afterId).toBeNull();
  });

  it("resetLogStream clears polling and allows a subsequent poll", async () => {
    // Arrange
    tailLogs.mockReturnValue(new Promise(() => {}));

    await act(async () => {
      root.render(<Probe />);
    });
    expect(__isLogStreamPollingForTests()).toBe(true);

    // Act
    const callsBeforeReset = tailLogs.mock.calls.length;
    tailLogs.mockResolvedValue({ events: [], next_cursor: null });
    await act(async () => {
      resetLogStream();
      await Promise.resolve();
    });

    // Assert
    expect(__isLogStreamPollingForTests()).toBe(false);
    expect(tailLogs.mock.calls.length).toBeGreaterThan(callsBeforeReset);
  });
});
