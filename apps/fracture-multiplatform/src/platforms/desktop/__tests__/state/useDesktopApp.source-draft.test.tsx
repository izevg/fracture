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

describe("useDesktopApp subscription draft vs save_config", () => {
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

  const DRAFT_URL = "https://draft.example/sub";

  it("installed source + different draft: network save keeps installed source, draft survives", async () => {
    await mount();
    const installed = latest!.baselineConfig!.subscription_source;
    expect(installed).toBeTruthy();
    const save = vi.spyOn(api, "saveConfig");
    const nextPort = latest!.baselineConfig!.local_port === 4321 ? 4322 : 4321;

    await act(async () => {
      latest!.setSubscriptionDraft({ sourceType: "url", url: DRAFT_URL, localFile: "" });
    });
    await act(async () => {
      latest!.setNetworkDraft({ ...latest!.networkDraft, local_port: nextPort });
    });
    await act(async () => {
      await latest!.handleSaveNetwork();
    });

    await vi.waitFor(() => {
      expect(save).toHaveBeenCalled();
    });
    expect(save.mock.calls.at(-1)![0].subscription_source).toEqual(installed);
    await expect(save.mock.results.at(-1)!.value).resolves.toBeUndefined();
    expect((await api.getConfig()).local_port).toBe(nextPort);
    expect(latest!.subscriptionDraft.url).toBe(DRAFT_URL);
  });

  it("no installed source + draft: payload carries no source, draft survives", async () => {
    __resetMockState("no-subscription");
    await mount();
    expect(latest!.baselineConfig!.subscription_source ?? null).toBeNull();
    const save = vi.spyOn(api, "saveConfig");
    const nextPort = latest!.baselineConfig!.local_port === 4321 ? 4322 : 4321;

    await act(async () => {
      latest!.setSubscriptionDraft({ sourceType: "url", url: DRAFT_URL, localFile: "" });
    });
    await act(async () => {
      latest!.setNetworkDraft({ ...latest!.networkDraft, local_port: nextPort });
    });
    await act(async () => {
      await latest!.handleSaveNetwork();
    });

    await vi.waitFor(() => {
      expect(save).toHaveBeenCalled();
    });
    expect(save.mock.calls.at(-1)![0].subscription_source ?? null).toBeNull();
    expect(latest!.subscriptionDraft.url).toBe(DRAFT_URL);
  });
});
