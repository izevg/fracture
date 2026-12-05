import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import * as ipc from "@/shared/ipc/tauri";
import type { AndroidPermissionStatus } from "@/types";

import { PermissionsView } from "..";

vi.mock("@/shared/ipc/tauri", () => ({
  checkAndroidVpnPermission: vi.fn(),
  getAndroidPermissionStatus: vi.fn(),
  listenAndroidPermissionStatusChanged: vi.fn(),
  openAndroidSettings: vi.fn(),
  prepareAndroidVpn: vi.fn(),
}));

it("updates Android readiness after permission actions and removes its listener", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const unlisten = vi.fn();
  const status: AndroidPermissionStatus = {
    sdk_version: 34, notifications_enabled: true, battery_optimization_ignored: false,
    installer_source: "sideload", can_install_packages: false,
  };
  vi.mocked(ipc.getAndroidPermissionStatus).mockResolvedValue(status);
  vi.mocked(ipc.checkAndroidVpnPermission).mockResolvedValue({ granted: false, needs_user_action: true });
  vi.mocked(ipc.prepareAndroidVpn).mockResolvedValue({ granted: true, needs_user_action: false });
  vi.mocked(ipc.listenAndroidPermissionStatusChanged).mockResolvedValue(unlisten);
  vi.mocked(ipc.openAndroidSettings).mockResolvedValue({ opened: "install_unknown_apps", fallback_used: false });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  try {
    await act(async () => root.render(<PermissionsView variant="mobile" />));
    expect(host.textContent).toContain("1 из 4 готово");
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="VPN-профиль"]')?.click());
    expect(ipc.prepareAndroidVpn).toHaveBeenCalledOnce();
    expect(host.textContent).toContain("2 из 4 готово");
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Установка обновлений"]')?.click());
    expect(ipc.openAndroidSettings).toHaveBeenCalledWith("install_unknown_apps");
    act(() => vi.mocked(ipc.listenAndroidPermissionStatusChanged).mock.calls[0]?.[0]({
      ...status, can_install_packages: true,
    }));
    expect(host.textContent).toContain("2 из 3 готово");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
  expect(unlisten).toHaveBeenCalledOnce();
});

it.each([
  { installer_source: "sideload", can_install_packages: false, visible: true },
  { installer_source: "sideload", can_install_packages: true, visible: false },
  { installer_source: "play_store", can_install_packages: false, visible: false },
] as const)("handles TV update permissions for $installer_source with install permission $can_install_packages", async ({
  installer_source, can_install_packages, visible,
}) => {
  const host = document.createElement("div");
  const root = createRoot(host);
  vi.mocked(ipc.getAndroidPermissionStatus).mockResolvedValue({
    sdk_version: 34,
    notifications_enabled: true,
    battery_optimization_ignored: true,
    installer_source,
    can_install_packages,
  });
  vi.mocked(ipc.checkAndroidVpnPermission).mockResolvedValue({ granted: true, needs_user_action: false });
  vi.mocked(ipc.listenAndroidPermissionStatusChanged).mockResolvedValue(vi.fn());
  vi.mocked(ipc.openAndroidSettings).mockClear().mockResolvedValue({ opened: "install_unknown_apps", fallback_used: false });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  try {
    await act(async () => root.render(<PermissionsView variant="tv" />));
    const install = host.querySelector<HTMLButtonElement>('[aria-label="Установка обновлений"]');
    expect(host.querySelector('[aria-label="Уведомления"]')).toBeNull();
    expect(host.textContent).toContain(visible ? "2 из 3 готово" : "2 из 2 готово");
    if (visible) {
      expect(install).not.toBeNull();
      await act(async () => install?.click());
      expect(ipc.openAndroidSettings).toHaveBeenCalledExactlyOnceWith("install_unknown_apps");
    } else {
      expect(install).toBeNull();
      expect(ipc.openAndroidSettings).not.toHaveBeenCalled();
    }
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
