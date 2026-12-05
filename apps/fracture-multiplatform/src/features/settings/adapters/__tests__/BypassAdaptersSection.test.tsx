import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import * as ipc from "@/shared/ipc/tauri";

import { BypassAdaptersSection } from "..";

vi.mock("@/shared/ipc/tauri", () => ({
  getVkAuthStatus: vi.fn(),
  logoutVk: vi.fn(),
  testVkTurnCredentials: vi.fn(),
}));

it("masks the account ID and offers phone pairing after TV logout", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const onStartTvPairing = vi.fn();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.mocked(ipc.getVkAuthStatus).mockResolvedValue({ connected: true, user_id: "12345678" });
  vi.mocked(ipc.logoutVk).mockResolvedValue({ connected: false });
  vi.mocked(ipc.testVkTurnCredentials).mockResolvedValue({ server_count: 2, ttl_secs: 60 });
  const button = (label: string) => Array.from(host.querySelectorAll("button")).find((b) => b.textContent === label);
  try {
    await act(async () => root.render(<BypassAdaptersSection variant="tv" webRtcReady onStartTvPairing={onStartTvPairing} />));
    expect(host.textContent).toContain("Авторизован · ID ••••5678");
    expect(host.textContent).not.toContain("12345678");
    expect(host.textContent).toContain("Сигнальный канал WebRTC");
    expect(host.textContent).toContain("Параметры медиа-сигналинга берутся из подписки.");
    expect(host.textContent).toContain("Готов · из подписки");
    await act(async () => button("Проверить канал")?.click());
    expect(ipc.testVkTurnCredentials).toHaveBeenCalledOnce();
    await act(async () => button("Выйти")?.click());
    await act(async () => button("Войти по QR с телефона")?.click());
    expect(onStartTvPairing).toHaveBeenCalledWith("vk_auth");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
