import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { NavMode } from "@/features/navigation";
import { MobileAppFrame } from "@/platforms/mobile/MobileApp";
import { useMobileApp } from "@/platforms/mobile/useMobileApp";
import * as ipc from "@/shared/ipc/tauri";
import {
  __receiveMockTvPairing, __resetMockState, emitMockEvent, getTvPairingStatus,
} from "@/shared/ipc/mock";
import { button, click, enterValue, escape, present, useUiTest, waitForUi } from "@/shared/testing/ui";
import type { AndroidPermissionStatus, AndroidVpnStatus, DesktopUpdate } from "@/types";

vi.mock("@/shared/ipc/tauri", async () => ({
  ...await import("@/shared/ipc/mock"),
  isTauriRuntime: () => true,
}));

const subscriptionUrl = "https://sub.example.test/replacement";
const subscriptionBody = "vless://9b87f401-4ae5-4bb5-b751-69f6a39e9519@edge.example.test:443?security=tls#Replacement";
const offer = {
  status: "available", version: "2.0.0", notes: "### Added\n- Работа с профилями.",
  can_install: true, installer_source: "sideload", staged: false,
} satisfies DesktopUpdate;

function App({ mode = "bottom" }: { mode?: NavMode }) {
  return <MobileAppFrame app={useMobileApp()} navMode={mode} />;
}

async function back() {
  await act(async () => expect(window.__fractureBack?.()).toBe("handled"));
}

async function openSystemSettings(mode: NavMode = "bottom") {
  await click("Настройки");
  if (mode === "bottom") await click("Система");
}

function expectHome() {
  present("h1", /^Подключение$/);
  button("Сменить сервер");
}

function expectWizardStep(step: number) {
  expect(document.querySelector(`[aria-label="Шаг ${step} из 3"]`)).not.toBeNull();
}

describe("Android app recovery paths", () => {
  const ui = useUiTest();

  beforeEach(() => __resetMockState("configured-offline"));
  afterEach(() => __resetMockState("configured-offline"));

  it.each([
    ["bottom", "configured-offline"],
    ["rail", "connected"],
    ["tv", "connected"],
  ] as const)("restores connection after deleting the only subscription on %s (%s)", async (mode, scenario) => {
    __resetMockState(scenario);
    const remove = vi.spyOn(ipc, "deleteAndroidSubscription");
    const install = vi.spyOn(ipc, "installAndroidSubscription");
    await ui.mount(<App mode={mode} />);
    button(scenario === "connected" ? "Отключить" : "Подключить");
    await click("Серверы");
    if (mode === "bottom") await click("Подписка");
    await click("Удалить подписку");
    await click("Удалить");

    expect(remove).toHaveBeenCalledOnce();
    expect(await ipc.getStoredAndroidSubscription()).toBeNull();
    present("p", /Подписка не добавлена/);
    if (mode === "bottom") await click("Серверы", document.querySelector('[aria-label="Разделы серверов"]') ?? undefined);
    present("p", /Добавьте подписку, чтобы выбрать сервер/);
    await back();
    present("h2", /Сервер не выбран/);
    expect(document.querySelector("main")?.textContent).not.toContain("Отключить");
    await click("Сменить сервер");

    if (mode === "tv") {
      await click("Импорт по QR с телефона");
      await waitForUi(() => expect(document.querySelector('svg[aria-label^="QR-код"]')).not.toBeNull());
      await act(async () => {
        expect(__receiveMockTvPairing({ mode: "subscription", payload_kind: "url", value: subscriptionUrl })).toBe(true);
      });
      await waitForUi(() => button("Импорт по QR с телефона"));
      expect(await getTvPairingStatus()).toBeNull();
    } else {
      if (mode === "bottom") await click("Подключить подписку");
      await enterValue(document.querySelector('input[type="url"]'), subscriptionUrl);
      await click("Сохранить");
    }

    expect(install).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ subscriptionUrl }));
    await back();
    await click("Подключить");
    await waitForUi(() => button("Отключить"));
  });

  it.each(["getMobileOnboarding", "getMobileRuntimeStatus", "getStoredAndroidSubscription"] as const)(
    "offers Retry and a way home when %s fails at startup",
    async (command) => {
      __resetMockState("wizard-first-run");
      const load = vi.spyOn(ipc, command).mockRejectedValueOnce(new Error("storage unavailable"));
      await ui.mount(<App />);
      present('[role="alert"]', /Не удалось загрузить/);
      button("Повторить");
      await click("К подключению");
      expectHome();
      await click("Мастер настройки", document.querySelector("header") ?? undefined);
      await click("Повторить");
      expect(load.mock.calls.length).toBeGreaterThan(1);
      present("h2", /Подключите подписку/);
      expectWizardStep(1);
      button("Продолжить");
    },
  );

  it("recovers revoked VPN and system permissions through the real permission screen", async () => {
    __resetMockState("connected");
    const ready: AndroidPermissionStatus = {
      sdk_version: 34, notifications_enabled: true, battery_optimization_ignored: true,
      installer_source: "sideload", can_install_packages: true,
    };
    const revoked: AndroidPermissionStatus = {
      ...ready, notifications_enabled: false, battery_optimization_ignored: false, can_install_packages: false,
    };
    const revokedVpn = { state: "revoked", listening: false, seq: 1 } satisfies AndroidVpnStatus;
    const load = vi.spyOn(ipc, "getAndroidPermissionStatus").mockResolvedValue(ready);
    const vpn = vi.spyOn(ipc, "checkAndroidVpnPermission").mockResolvedValue({ granted: true, needs_user_action: false });
    const vpnStatus = vi.spyOn(ipc, "getAndroidVpnStatus");
    const prepare = vi.spyOn(ipc, "prepareAndroidVpn").mockResolvedValue({ granted: true, needs_user_action: false });
    const settings = vi.spyOn(ipc, "openAndroidSettings").mockResolvedValue({ opened: "app_details", fallback_used: false });
    await ui.mount(<App />);
    await openSystemSettings();
    await click("Разрешения Android");
    present("div", /^3 из 3 готово$/);

    vpn.mockResolvedValue({ granted: false, needs_user_action: false });
    vpnStatus.mockResolvedValue(revokedVpn);
    load.mockResolvedValue(revoked);
    await act(async () => {
      emitMockEvent("permissionStatusChanged", revoked);
      emitMockEvent("vpnStatusChanged", revokedVpn);
    });

    await waitForUi(() => present("div", /^0 из 4 готово$/));
    for (const name of ["VPN-профиль", "Уведомления", "Энергосбережение", "Установка обновлений"]) {
      expect(button(name).textContent?.trim()).toBe("Разрешить");
      await click(name);
    }
    expect(prepare).toHaveBeenCalledOnce();
    expect(settings.mock.calls).toEqual([
      ["request_notifications_permission"], ["battery_optimization_request"], ["install_unknown_apps"],
    ]);

    vpn.mockResolvedValue({ granted: true, needs_user_action: false });
    load.mockResolvedValue(ready);
    await act(async () => window.dispatchEvent(new Event("focus")));
    await waitForUi(() => present("div", /^3 из 3 готово$/));
    await back();
    await back();
    expectHome();
    await click("Подключить");
    await waitForUi(() => button("Отключить"));
  });

  it.each(["rejected", "empty-address", "loopback-address"] as const)("provides Wi-Fi guidance, Retry and Skip when TV pairing has %s", async (failure) => {
    __resetMockState("wizard-first-run");
    const start = vi.spyOn(ipc, "startTvPairing");
    if (failure === "rejected") start.mockRejectedValueOnce(new Error("LAN unavailable"));
    else start.mockResolvedValueOnce({
      lan_ip: failure === "loopback-address" ? "127.0.0.1" : "",
      pair_url: failure === "loopback-address" ? "http://127.0.0.1:18765/pair?t=unreachable" : "",
      port: 18765, pairing_code: "123-456",
      mode: "subscription", expires_at_unix: Math.floor(Date.now() / 1000) + 300,
    });
    await ui.mount(<App mode="tv" />);
    await waitForUi(() => present('[role="status"]', /Подключите телевизор к Wi-Fi/));
    button("Пропустить");
    await click("Повторить");
    await waitForUi(() => expect(document.querySelector('svg[aria-label^="QR-код"]')).not.toBeNull());
    expect(start.mock.calls).toEqual([["subscription"], ["subscription"]]);
    await click("Пропустить");
    expectHome();
    await waitForUi(() => expect(document.querySelector('svg[aria-label^="QR-код"]')).toBeNull());
  });

  it.each(["url", "body"] as const)("installs a manually entered %s after clipboard denial", async (kind) => {
    __resetMockState("wizard-first-run");
    const clipboard = vi.fn().mockRejectedValue(new DOMException("Clipboard denied", "NotAllowedError"));
    const descriptor = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { readText: clipboard } });
    try {
      const install = vi.spyOn(ipc, "installAndroidSubscription");
      await ui.mount(<App />);
      if (kind === "body") await click("Вставить конфигурацию текстом");
      await click("Вставить");
      present('[role="alert"]', /Буфер обмена недоступен/);
      await enterValue(document.querySelector(kind === "body" ? "textarea" : 'input[type="url"]'), kind === "body" ? subscriptionBody : subscriptionUrl);
      await click("Продолжить");
      expect(install).toHaveBeenCalledExactlyOnceWith(expect.objectContaining(kind === "body"
        ? { subscriptionBody } : { subscriptionUrl }));
      expectWizardStep(2);
      button("Пропустить");
    } finally {
      if (descriptor) Object.defineProperty(navigator, "clipboard", descriptor);
      else Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it("recovers from update progress failure and offers both defer and Back", async () => {
    vi.spyOn(ipc, "checkDesktopUpdate").mockResolvedValue(offer);
    let rejectDownload: (error: string) => void = () => { throw new Error("Update did not start"); };
    const install = vi.spyOn(ipc, "installDesktopUpdate").mockImplementationOnce(() => {
      emitMockEvent("desktop-update-progress", {
        phase: "downloading", percent: 24, downloaded_bytes: 24, total_bytes: 100,
      });
      return new Promise<void>((_, reject) => { rejectDownload = reject; });
    }).mockRejectedValueOnce("network");
    await ui.mount(<App />);
    await openSystemSettings();
    await click("Проверить обновления");
    await click("Установить и перезапустить");
    present('[role="status"]', /24%/);
    await act(async () => rejectDownload("network"));
    present('[role="alert"]', /Не удалось получить релиз/);
    await click("Установить и перезапустить");
    expect(install.mock.calls).toEqual([[offer.version], [offer.version]]);
    await click("Напомнить позже");
    button("Разрешения Android");
    await click("Обновление 2.0.0");
    await click("Назад");
    button("Разрешения Android");
  });

  it("keeps direct connection actionable while signaling and update lookup are unavailable", async () => {
    const update = vi.spyOn(ipc, "checkDesktopUpdate").mockRejectedValueOnce("network").mockResolvedValueOnce(offer);
    vi.spyOn(ipc, "getAndroidTransportPaths").mockRejectedValue(new Error("relay unavailable"));
    await ui.mount(<App />);
    await openSystemSettings();
    await click("Проверить обновления");
    present('[role="alert"]', /Не удалось проверить обновления/);
    await click("Проверить обновления");
    expect(update).toHaveBeenCalledTimes(2);
    await back();
    await back();
    present('[role="status"]', /Не удалось загрузить пути подключения/);
    await click("Подключить");
    await waitForUi(() => button("Отключить"));
  });

  it("can replace a subscription when no imported profiles are supported", async () => {
    const load = ipc.getStoredAndroidSubscription;
    vi.spyOn(ipc, "getStoredAndroidSubscription").mockImplementation(async () => {
      const stored = await load();
      if (!stored) throw new Error("Mock subscription missing");
      const capabilities = { profiles: [], supported_profile_count: 0 };
      return {
        ...stored,
        preview: { ...stored.preview, capabilities, selected_profile_tag: null },
        capabilities,
        selected_profile_tag: null,
      };
    });
    await ui.mount(<App />);
    await click("Сменить сервер");
    present("p", /^Нет поддерживаемых серверов$/);
    await click("Подключить подписку");
    await click("Заменить подписку");
    await enterValue(document.querySelector('input[type="url"]'), subscriptionUrl);
    await click("Сохранить");
    await back();
    button("Подключить");
  });

  it("cancels delete confirmation with hardware Back before leaving the Servers tab", async () => {
    const remove = vi.spyOn(ipc, "deleteAndroidSubscription");
    await ui.mount(<App mode="tv" />);
    await click("Серверы");
    await click("Удалить подписку");
    expect(document.querySelector('[aria-label="Удаление подписки"]')).not.toBeNull();
    await back();
    expect(document.querySelector('[aria-label="Удаление подписки"]')).toBeNull();
    button("Удалить подписку");
    expect(remove).not.toHaveBeenCalled();
    expect(await ipc.getStoredAndroidSubscription()).not.toBeNull();
    await back();
    expectHome();
  });

  it.each(["bottom", "rail", "tv"] as const)("unwinds overlays and each non-home tab with hardware Back on %s", async (mode) => {
    vi.spyOn(ipc, "checkDesktopUpdate").mockResolvedValue(offer);
    await ui.mount(<App mode={mode} />);
    for (const tab of ["Серверы", "Маршруты", "Настройки"]) {
      await click(tab);
      await back();
      expectHome();
    }

    await openSystemSettings(mode);
    await click("Разрешения Android");
    present("h2", /^Разрешения /);
    await back();
    button("Разрешения Android");

    await click("Что нового");
    present("h2", /Что нового/);
    await back();
    button("Что нового");

    await click("Проверить обновления");
    present("h2", /Доступно обновление/);
    await back();
    button("Обновление 2.0.0");

    if (mode === "tv") {
      await click("Открыть журнал");
      button("Назад");
      await back();
      button("Открыть журнал");
      await click("Серверы");
      await click("Импорт по QR с телефона");
      await waitForUi(() => expect(document.querySelector('svg[aria-label^="QR-код"]')).not.toBeNull());
      await back();
      button("Импорт по QR с телефона");
      expect(document.activeElement?.closest("[hidden]")).toBeNull();
    }
    await back();
    expectHome();
    expect(window.__fractureBack?.()).toBe("unhandled");
  });

  it.each(["bottom", "rail", "tv"] as const)("walks backward through every wizard step on %s", async (mode) => {
    __resetMockState("wizard-first-run");
    await ui.mount(<App mode={mode} />);
    if (mode === "tv") {
      await waitForUi(() => expect(document.querySelector('svg[aria-label^="QR-код"]')).not.toBeNull());
      await act(async () => {
        expect(__receiveMockTvPairing({ mode: "subscription", payload_kind: "url", value: subscriptionUrl })).toBe(true);
      });
      await waitForUi(() => expectWizardStep(2));
    } else {
      await enterValue(document.querySelector('input[type="url"]'), subscriptionUrl);
      await click("Продолжить");
      expectWizardStep(2);
    }
    if (document.querySelector("main")?.textContent?.includes("Подтвердить и настроить разрешения")) {
      await click("Подтвердить и настроить разрешения");
    }
    await click("Продолжить");
    expectWizardStep(3);
    await back();
    expectWizardStep(2);
    await escape();
    expect(document.querySelector('[aria-label="Шаг 2 из 3"]')).toBeNull();
    button("Использовать сохранённую подписку");
    await back();
    expectHome();
  });
});
