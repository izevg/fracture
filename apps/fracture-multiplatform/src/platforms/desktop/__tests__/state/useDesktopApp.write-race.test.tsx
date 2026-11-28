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

describe("useDesktopApp serialized config writes", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    __resetMockState("connected");
    latest = null;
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
  });

  async function mount() {
    await act(async () => {
      root.render(<Probe />);
    });
    await vi.waitFor(() => {
      expect(latest?.baselineConfig).not.toBeNull();
    });
  }

  it("onboarding flush and network save queued back-to-back keep both changes", async () => {
    await mount();
    const base = latest!.baselineConfig!;
    const nextPort = base.local_port === 4321 ? 4322 : 4321;

    await act(async () => {
      latest!.setNetworkDraft({ ...latest!.networkDraft, local_port: nextPort });
    });
    await act(async () => {
      latest!.completeOnboarding();
      await latest!.handleSaveNetwork();
    });

    await vi.waitFor(async () => {
      const saved = await api.getConfig();
      expect(saved.local_port).toBe(nextPort);
      expect(saved.onboarding?.completed_at).toBeTruthy();
    });
  });

  it("a reload racing an in-flight save does not resurrect the pre-save baseline", async () => {
    const original = api.saveConfig;
    let release: () => void = () => undefined;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    // Installed before mount so the queue captures the spy.
    vi.spyOn(api, "saveConfig").mockImplementation(async (config) => {
      await gate;
      await original(config);
    });
    await mount();
    const nextPort = latest!.baselineConfig!.local_port === 4321 ? 4322 : 4321;

    await act(async () => {
      latest!.setNetworkDraft({ ...latest!.networkDraft, local_port: nextPort });
    });
    let pending: Promise<void> | undefined;
    await act(async () => {
      pending = latest!.handleSaveNetwork();
    });
    // Reload while the write is parked inside the queue.
    let reload: Promise<void> | undefined;
    await act(async () => {
      reload = latest!.retryBootstrap();
    });
    release();
    await act(async () => {
      await pending;
      await reload;
    });

    expect(latest!.baselineConfig!.local_port).toBe(nextPort);
    expect(latest!.networkDraft.local_port).toBe(nextPort);
    expect((await api.getConfig()).local_port).toBe(nextPort);
  });

  it("selectProfile IPC in flight while the onboarding debounce fires keeps the new profile", async () => {
    await mount();
    const tag = (latest!.baselineConfig!.selected_profile_tag ?? "") + "-x";
    const original = api.selectProfile;
    let release: () => void = () => undefined;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const spy = vi.spyOn(api, "selectProfile").mockImplementation(async (t) => {
      await gate;
      return original(t);
    });
    vi.useFakeTimers();
    try {
      let pending: Promise<void> | undefined;
      await act(async () => {
        pending = latest!.selectProfile(tag);
        await Promise.resolve();
      });
      expect(spy).toHaveBeenCalled();
      await act(async () => {
        latest!.completeOnboarding();
        // Debounce fires while selectProfile is still parked on the gate.
        await vi.advanceTimersByTimeAsync(2000);
      });
      release();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(50);
        await pending;
      });
    } finally {
      vi.useRealTimers();
    }
    await vi.waitFor(async () => {
      const saved = await api.getConfig();
      expect(saved.onboarding?.completed_at).toBeTruthy();
      expect(saved.selected_profile_tag).toBe(tag);
    });
  });

  it("telemetry heal (updateSubscription) is queued: a later onboarding flush keeps the service-updated profile", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh Mac OS X");
    vi.spyOn(api, "getMetrics").mockResolvedValue({
      source: "unavailable",
      ping_ms: null,
      rx_bps: null,
      tx_bps: null,
    } as Awaited<ReturnType<typeof api.getMetrics>>);
    const healTag = "healed-by-service";
    const updateSpy = vi.spyOn(api, "updateSubscription").mockImplementation(async () => {
      await api.selectProfile(healTag);
      return { phases: [] } as unknown as Awaited<ReturnType<typeof api.updateSubscription>>;
    });
    await mount();
    await vi.waitFor(() => {
      expect(updateSpy).toHaveBeenCalled();
    });
    // The heal reloads the baseline inside the same queue slot (no stale tag left).
    await vi.waitFor(() => {
      expect(latest!.baselineConfig!.selected_profile_tag).toBe(healTag);
    });
    await act(async () => {
      latest!.completeOnboarding();
    });
    await vi.waitFor(async () => {
      const saved = await api.getConfig();
      expect(saved.onboarding?.completed_at).toBeTruthy();
      expect(saved.selected_profile_tag).toBe(healTag);
    });
  });

  it("a slow wake reload with Save Tuning queued behind it ends with the saved tuning draft", async () => {
    await mount();
    const original = api.getConfig;
    let release: () => void = () => undefined;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    vi.spyOn(api, "getConfig").mockImplementation(async () => {
      await gate;
      return original();
    });
    const nextTuning = { profile: "conservative" as const, custom_overlay: null };
    await act(async () => {
      latest!.setTuningDraft(nextTuning);
    });
    let reload: Promise<void> | undefined;
    let save: Promise<void> | undefined;
    await act(async () => {
      reload = latest!.retryBootstrap();
      save = latest!.handleSaveTuning();
      await Promise.resolve();
    });
    release();
    await act(async () => {
      await reload;
      await save;
    });
    const saved = await original();
    expect(saved.transport_tuning?.profile).toBe("conservative");
    expect(latest!.tuningDraft.profile).toBe("conservative");
  });
});
