import { describe, expect, it, vi } from "vitest";

import type { AppConfig } from "@/types";

import { createConfigWriteQueue } from "@/features/settings/useConfigWriteQueue";
import { DEFAULT_MIXED_PORT } from "@/shared/constants";

function cfg(over: Partial<AppConfig> = {}): AppConfig {
  return {
    local_port: DEFAULT_MIXED_PORT,
    subscription_metadata: { profile_count: 0 },
    managed_network_services: ["Wi-Fi"],
    manage_winhttp: false,
    whitelist: [],
    bypass: [],
    ...over,
  } as AppConfig;
}

function harness(initial: AppConfig | null) {
  let baseline = initial;
  let disk: AppConfig | null = initial;
  const order: string[] = [];
  const q = createConfigWriteQueue({
    getBaseline: () => baseline,
    setBaseline: (c) => {
      baseline = c;
    },
    saveConfig: async (c) => {
      // Slow disk so un-serialized writers would interleave.
      await new Promise((r) => setTimeout(r, c.local_port === 9999 ? 20 : 1));
      order.push(`port=${c.local_port}`);
      disk = JSON.parse(JSON.stringify(c)) as AppConfig;
    },
  });
  return { q, order, disk: () => disk, baseline: () => baseline, setBaseline: (c: AppConfig) => { baseline = c; } };
}

describe("createConfigWriteQueue", () => {
  it("overlapping onboarding flush + network save keeps both", async () => {
    const h = harness(cfg());
    const net = h.q.writeConfig((latest) => ({
      ...(latest as AppConfig),
      local_port: 9999,
    }));
    const onb = h.q.writeOnboarding({ completed_at: "2026-01-01T00:00:00Z" });
    await Promise.all([net, onb]);
    expect(h.disk()?.local_port).toBe(9999);
    expect(h.disk()?.onboarding?.completed_at).toBe("2026-01-01T00:00:00Z");
    expect(h.order).toEqual(["port=9999", "port=9999"]);
  });

  it("a failed write does not poison the queue", async () => {
    const h = harness(cfg());
    await expect(
      h.q.writeConfig(() => {
        throw new Error("boom");
      }),
    ).rejects.toThrow("boom");
    await h.q.writeOnboarding({ completed_at: "x" });
    expect(h.disk()?.onboarding?.completed_at).toBe("x");
  });

  it("onboarding write with null baseline waits for hydration", async () => {
    const h = harness(null);
    let done = false;
    const p = h.q.writeOnboarding({ completed_at: "later" }).then(() => {
      done = true;
    });
    await new Promise((r) => setTimeout(r, 10));
    expect(done).toBe(false);
    expect(h.disk()).toBeNull();
    await h.q.resetBaseline(async () => cfg({ local_port: 4242 }));
    await p;
    expect(h.disk()?.local_port).toBe(4242);
    expect(h.disk()?.onboarding?.completed_at).toBe("later");
  });

  it("cancelPending releases a hydration waiter without writing", async () => {
    const h = harness(null);
    const p = h.q.writeOnboarding({ completed_at: "never" });
    h.q.cancelPending();
    await p;
    expect(h.disk()).toBeNull();
  });

  it("writeConfig builds from the baseline at write time, not enqueue time", async () => {
    const h = harness(cfg());
    const first = h.q.writeOnboarding({ completed_at: "a" });
    const second = h.q.writeConfig((latest) => ({ ...latest!, local_port: 9999 }));
    await Promise.all([first, second]);
    expect(h.disk()?.local_port).toBe(9999);
    expect(h.disk()?.onboarding?.completed_at).toBe("a");
  });

  it("resetBaseline loader runs after an in-flight write and observes it", async () => {
    const h = harness(cfg());
    const inflight = h.q.writeConfig((latest) => ({ ...latest!, local_port: 9999 }));
    let loaderSawDisk = -1;
    const reset = h.q.resetBaseline(async () => {
      loaderSawDisk = h.disk()?.local_port ?? -1;
      return h.disk() as AppConfig;
    });
    const [, loaded] = await Promise.all([inflight, reset]);
    expect(loaderSawDisk).toBe(9999);
    expect(loaded.local_port).toBe(9999);
    expect(h.baseline()?.local_port).toBe(9999);
  });

  it("runExclusive keeps onboarding flush after the reload and preserves the mutation", async () => {
    const h = harness(cfg());
    let service = cfg({ selected_profile_tag: "old" } as Partial<AppConfig>);
    const excl = h.q.runExclusive(
      async () => {
        await new Promise((r) => setTimeout(r, 10));
        service = { ...service, selected_profile_tag: "new" } as AppConfig;
      },
      async () => service,
    );
    const onb = h.q.writeOnboarding({ completed_at: "z" });
    await Promise.all([excl, onb]);
    expect(
      (h.disk() as unknown as { selected_profile_tag?: string }).selected_profile_tag,
    ).toBe("new");
    expect(h.disk()?.onboarding?.completed_at).toBe("z");
  });

  it("runExclusive reloads in the same slot even when the task throws", async () => {
    const h = harness(cfg());
    let service = cfg({ selected_profile_tag: "old" } as Partial<AppConfig>);
    const excl = h.q.runExclusive(
      async () => {
        service = { ...service, selected_profile_tag: "partial" } as AppConfig;
        throw new Error("task failed");
      },
      async () => service,
    );
    const onb = h.q.writeOnboarding({ completed_at: "z" });
    await expect(excl).rejects.toThrow("task failed");
    await onb;
    expect(
      (h.disk() as unknown as { selected_profile_tag?: string }).selected_profile_tag,
    ).toBe("partial");
  });

  it("runExclusive resolves config null when the reload fails and task succeeded", async () => {
    const h = harness(cfg());
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const out = await h.q.runExclusive(
      async () => 7,
      async () => {
        throw new Error("reload failed");
      },
    );
    expect(out).toEqual({ result: 7, config: null });
    expect(warn).toHaveBeenCalled();
    warn.mockRestore();
  });

  it("onLoaded runs before the next queued write starts", async () => {
    const h = harness(cfg());
    const events: string[] = [];
    const excl = h.q.runExclusive(
      async () => undefined,
      async () => cfg({ local_port: 5555 }),
      () => events.push("onLoaded"),
    );
    const next = h.q.writeConfig((latest) => {
      events.push(`write-build:${latest?.local_port}`);
      return latest as AppConfig;
    });
    const reset = h.q.resetBaseline(
      async () => cfg({ local_port: 6666 }),
      () => events.push("onLoaded-reset"),
    );
    await Promise.all([excl, next, reset]);
    expect(events).toEqual(["onLoaded", "write-build:5555", "onLoaded-reset"]);
  });
});
