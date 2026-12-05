import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import * as ipc from "@/shared/ipc/tauri";
import type { UpdateProgressEvent } from "@/types";

import { UpdateAvailableView, type UpdateAvailableViewProps } from "..";

vi.mock("@/shared/ipc/tauri", () => ({
  installDesktopUpdate: vi.fn(),
  onUpdateProgress: vi.fn(),
}));

const props: UpdateAvailableViewProps = {
  variant: "desktop",
  offer: { status: "available", version: "2.0.0", notes: "### Added\n- Сигнальный канал WebRTC", can_install: true, staged: false },
  installedVersion: "1.0.0",
  onRemindLater: vi.fn(),
  onSkipVersion: vi.fn(),
};

it("subscribes before installing, handles progress, and unsubscribes at completion", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const cleanup = vi.fn();
  const onInstalled = vi.fn();
  let finish = () => {};
  let emit: (event: UpdateProgressEvent) => void = () => {};
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.mocked(ipc.onUpdateProgress).mockImplementation(async (callback) => {
    emit = callback;
    return cleanup;
  });
  vi.mocked(ipc.installDesktopUpdate).mockImplementation(() => new Promise<void>((resolve) => { finish = resolve; }));
  try {
    act(() => root.render(<UpdateAvailableView {...props} onInstalled={onInstalled} />));
    const primary = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Установить и перезапустить");
    await act(async () => primary?.click());
    expect(ipc.onUpdateProgress).toHaveBeenCalledBefore(vi.mocked(ipc.installDesktopUpdate));
    expect(ipc.installDesktopUpdate).toHaveBeenCalledWith("2.0.0");
    act(() => emit({ phase: "downloading", downloaded_bytes: 500, total_bytes: 1_000, percent: null }));
    expect(host.querySelector('[role="progressbar"]')?.getAttribute("aria-valuenow")).toBe("50");
    act(() => emit({ phase: "verifying", downloaded_bytes: 1_000, total_bytes: 1_000, percent: 100 }));
    expect(host.textContent).toContain("Проверка подписи…");
    act(() => emit({ phase: "installing", downloaded_bytes: 1_000, total_bytes: 1_000, percent: 100 }));
    expect(host.textContent).toContain("Установка обновления…");
    await act(async () => finish());
    expect(cleanup).toHaveBeenCalledOnce();
    expect(onInstalled).toHaveBeenCalledOnce();
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("opens Google Play when the install is managed by the store", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.mocked(ipc.installDesktopUpdate).mockReset().mockResolvedValue(undefined);
  vi.mocked(ipc.onUpdateProgress).mockClear();
  try {
    act(() => root.render(<UpdateAvailableView {...props} variant="mobile" offer={{ ...props.offer, installer_source: "play_store" }} />));
    const primary = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Открыть Google Play");
    await act(async () => primary?.click());
    expect(ipc.installDesktopUpdate).toHaveBeenCalledExactlyOnceWith("2.0.0");
    expect(ipc.onUpdateProgress).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
