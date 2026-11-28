import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  createPersistQueue,
  ONBOARDING_PERSIST_DEBOUNCE_MS,
} from "@/features/onboarding/state/persistQueue";

describe("persistQueue", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("debounces writes to 300ms and keeps the latest value", async () => {
    const writes: number[] = [];
    const queue = createPersistQueue<number>(async (value) => {
      writes.push(value);
    });

    queue.enqueue(() => 1);
    queue.enqueue((prev) => (prev ?? 0) + 10);
    queue.enqueue((prev) => (prev ?? 0) + 100);

    expect(writes).toEqual([]);
    await vi.advanceTimersByTimeAsync(ONBOARDING_PERSIST_DEBOUNCE_MS - 1);
    expect(writes).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    await queue.flush();

    expect(writes).toEqual([111]);
    queue.dispose();
  });

  it("serializes overlapping saves so later merges win", async () => {
    const writes: string[] = [];
    let releaseFirst: (() => void) | undefined;
    const firstGate = new Promise<void>((resolve) => {
      releaseFirst = resolve;
    });
    let calls = 0;

    const queue = createPersistQueue<string>(async (value) => {
      calls += 1;
      if (calls === 1) {
        await firstGate;
      }
      writes.push(value);
    }, 0);

    queue.enqueueValue("a");
    await Promise.resolve();
    queue.enqueue((prev) => `${prev ?? ""}-b`);
    releaseFirst?.();
    await queue.flush();
    await queue.flush();

    expect(writes[writes.length - 1]).toBe("a-b");
    queue.dispose();
  });

  it("functional merge does not drop a concurrent patch", async () => {
    const writes: Array<{ step?: string; dismissed?: boolean }> = [];
    const queue = createPersistQueue<{ step?: string; dismissed?: boolean }>(
      async (value) => {
        writes.push(value);
      },
    );

    queue.enqueue(() => ({ step: "welcome" }));
    queue.enqueue((prev) => ({ ...prev, dismissed: true }));
    await vi.advanceTimersByTimeAsync(ONBOARDING_PERSIST_DEBOUNCE_MS);
    await queue.flush();

    expect(writes).toEqual([{ step: "welcome", dismissed: true }]);
    queue.dispose();
  });

  it("dispose flushes a pending write immediately", async () => {
    const writes: number[] = [];
    const queue = createPersistQueue<number>(async (value) => {
      writes.push(value);
    });

    queue.enqueueValue(42);
    expect(writes).toEqual([]);
    queue.dispose();
    await vi.advanceTimersByTimeAsync(0);
    await Promise.resolve();
    await Promise.resolve();

    expect(writes).toEqual([42]);
  });
});
