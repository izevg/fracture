import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { DesktopApp } from "@/app/App";
import * as ipc from "@/shared/ipc/tauri";
import { __resetMockState, __setMockMacosService, emitMockEvent } from "@/shared/ipc/mock";
import { button, click, enterValue, escape, present, useUiTest, waitForUi } from "@/shared/testing/ui";
import type { DesktopUpdate } from "@/types";

vi.mock("@/shared/ipc/tauri", async () => ({
  ...await import("@/shared/ipc/mock"),
  isTauriRuntime: () => true,
}));

const replacement = "https://sub.example.test/desktop-replacement";
const offer = {
  status: "available", version: "2.0.0", notes: "### Added\n- Обновление подключения.",
  can_install: true, staged: false,
} satisfies DesktopUpdate;

function dialog() {
  const modal = document.querySelector('[role="dialog"]');
  if (!modal) throw new Error("Expected an open dialog");
  return modal;
}

async function openServers() {
  await click("Серверы", document.querySelector("nav") ?? undefined);
}

async function openHome() {
  await click("Подключение", document.querySelector("nav") ?? undefined);
}

async function installReplacement() {
  await enterValue(dialog().querySelector("input"), replacement);
  await click("Добавить", dialog());
  await waitForUi(() => expect(document.querySelector('[role="dialog"]')).toBeNull());
}

describe("Desktop recovery paths", () => {
  const ui = useUiTest();

  beforeEach(() => __resetMockState("configured-offline"));

  it.each(["configured-offline", "connected"] as const)("deletes the only subscription and reconnects after replacing it (%s)", async (scenario) => {
    __resetMockState(scenario);
    const remove = vi.spyOn(ipc, "deleteSubscription");
    const install = vi.spyOn(ipc, "installSubscription");
    await ui.mount(<DesktopApp />);
    button(scenario === "connected" ? "Отключить" : "Подключить");

    await openServers();
    await click("Удалить");
    present("h2", /Удалить подписку\?/, dialog());
    await click("Удалить", dialog());

    expect(remove).toHaveBeenCalledOnce();
    const empty = await ipc.getConfig();
    expect(empty.subscription_source).toBeNull();
    expect(empty.selected_profile_tag).toBeNull();
    await openHome();
    present("h2", /Сервер не выбран/);
    present("h3", /Подписка не установлена/);
    await click("Добавить подписку");
    await click("Добавить");
    await installReplacement();

    expect(install).toHaveBeenCalledExactlyOnceWith({ url: replacement, localFile: null });
    await openHome();
    await click("Подключить");
    await waitForUi(() => button("Отключить"));
  });

  it.each(["getConfig", "getStatus"] as const)("repairs a failed %s bootstrap from the wizard", async (command) => {
    const load = vi.spyOn(ipc, command).mockRejectedValueOnce(new Error("storage unavailable"));
    await ui.mount(<DesktopApp />);
    present('[role="alert"]', /storage unavailable|Не удалось/);
    if (!document.querySelector('[data-screen="desktop-setup"]')) {
      await click("Мастер настройки", document.querySelector('[data-screen="desktop-connection"]') ?? undefined);
    }

    await click("Повторить");
    expect(load.mock.calls.length).toBeGreaterThan(1);
    await waitForUi(() => button("Подключить"));
    await openServers();
    button("Заменить");
  });

  it("recovers macOS service approval through Login Items and a status retry", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Macintosh)");
    __setMockMacosService({ daemonStatus: "requires_approval", unreachable: true });
    const nativeOpen = ipc.openMacosSettings;
    let settingsReturned = false;
    const settings = vi.spyOn(ipc, "openMacosSettings").mockImplementation(async (pane) => {
      await nativeOpen(pane);
      __setMockMacosService({ unreachable: false });
      settingsReturned = true;
    });
    await ui.mount(<DesktopApp />);
    await click("Далее · Подготовка среды");
    present('[role="alert"]', /Требуется подтверждение в macOS/);

    await click("Открыть Login Items");
    expect(settings).toHaveBeenCalledWith("login_items");
    await waitForUi(() => expect(settingsReturned).toBe(true));
    await click("Проверить снова");
    await waitForUi(() => button("Подключить"));
    present("button", /Сервис.* · OK/);
  });

  it("retries the permissions load and keeps the Firewall deep link actionable", async () => {
    vi.spyOn(ipc, "getDesktopPermissionsStatus").mockRejectedValueOnce(new Error("permissions unavailable"));
    const settings = vi.spyOn(ipc, "openMacosSettings");
    await ui.mount(<DesktopApp />);
    await click("Настройки", document.querySelector("nav") ?? undefined);
    await click("Права и защита");
    present('[role="alert"]', /Не удалось получить системные разрешения/);
    await click("Повторить");
    present("div", /^Сервис готов$/);
    await click("Kill Switch (Firewall)");
    expect(settings).toHaveBeenCalledWith("firewall");
    await escape();
    present("h1", /^Настройки и диагностика$/);
  });

  it("lets the user retry a network failure, defer, and Escape from the update modal", async () => {
    vi.spyOn(ipc, "getDesktopUpdateNotice").mockResolvedValue(offer);
    let failDownload: (error: string) => void = () => { throw new Error("Update did not start"); };
    const install = vi.spyOn(ipc, "installDesktopUpdate").mockImplementationOnce(() => {
      emitMockEvent("desktop-update-progress", {
        phase: "downloading", downloaded_bytes: 43, total_bytes: 100, percent: 43,
      });
      return new Promise<void>((_, reject) => { failDownload = reject; });
    }).mockRejectedValueOnce("network");
    await ui.mount(<DesktopApp />);
    await click("Доступно v2.0.0");
    await escape();
    expect(document.querySelector('[role="dialog"]')).toBeNull();

    await click("Доступно v2.0.0");
    await click("Установить и перезапустить", dialog());
    present('[role="status"]', /43%/, dialog());
    await act(async () => failDownload("network"));
    present('[role="alert"]', /Не удалось получить релиз/, dialog());
    await click("Установить и перезапустить", dialog());
    expect(install.mock.calls).toEqual([[offer.version], [offer.version]]);

    await click("Напомнить позже", dialog());
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    await openServers();
    button("Добавить");
  });

  it("opens a replacement flow when the provider returns no supported profiles", async () => {
    const original = ipc.getConfig;
    vi.spyOn(ipc, "getConfig").mockImplementation(async () => {
      const config = await original();
      if (config.subscription_source?.type === "url" && config.subscription_source.url === replacement) return config;
      return {
        ...config, selected_profile_tag: null,
        subscription_metadata: {
          ...config.subscription_metadata,
          profile_count: 0,
          capabilities: { profiles: [], supported_profile_count: 0 },
        },
      };
    });
    await ui.mount(<DesktopApp />);
    await openHome();
    present("h3", /Нет поддерживаемых профилей/);
    await click("Открыть серверы");
    await click("Добавить");
    await installReplacement();
    await openHome();
    button("Подключить");
  });

  it("keeps the direct connection usable when relay path discovery fails", async () => {
    vi.spyOn(ipc, "getTransportPaths").mockRejectedValue(new Error("relay unavailable"));
    await ui.mount(<DesktopApp />);
    present('[role="status"]', /Не удалось получить данные о путях подключения/);
    await click("Подключить");
    await waitForUi(() => button("Отключить"));
  });

  it("Escape cancels all subscription and reconnect confirmation dialogs without performing their actions", async () => {
    __resetMockState("connected");
    const remove = vi.spyOn(ipc, "deleteSubscription");
    const install = vi.spyOn(ipc, "installSubscription");
    const connect = vi.spyOn(ipc, "connect");
    await ui.mount(<DesktopApp />);
    await openServers();
    for (const action of ["Добавить", "Заменить", "Удалить"]) {
      await click(action);
      dialog();
      await escape();
      expect(document.querySelector('[role="dialog"]')).toBeNull();
      button(action);
    }
    expect(remove).not.toHaveBeenCalled();
    expect(install).not.toHaveBeenCalled();

    await openHome();
    const tunnel = [...document.querySelectorAll<HTMLInputElement>('input[type="radio"]')].find((radio) =>
      radio.parentElement?.textContent?.trim() === "TUN",
    );
    expect(tunnel?.disabled).toBe(false);
    await act(async () => tunnel?.click());
    present("h2", /Переподключиться/, dialog());
    await escape();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(connect).not.toHaveBeenCalled();
    button("Отключить");
  });

  it("Escape closes the routing confirmation without discarding the edited rule", async () => {
    const load = ipc.getConfig;
    vi.spyOn(ipc, "getConfig").mockImplementation(async () => {
      const config = await load();
      return {
        ...config,
        subscription_metadata: {
          ...config.subscription_metadata,
          capabilities: {
            ...config.subscription_metadata.capabilities,
            aggregate_features: [{ feature: "routing_rules", state: "available", source: "platform" }],
          },
        },
      };
    });
    const save = vi.spyOn(ipc, "saveRules");
    await ui.mount(<DesktopApp />);
    await click("Маршрутизация", document.querySelector("nav") ?? undefined);
    await enterValue(document.querySelector('input[placeholder="example.org"]'), "recovery.example.test");
    await click("Добавить");
    await click("Применить правила");
    present("h2", /^Подтвердите применение$/, dialog());
    await escape();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(save).not.toHaveBeenCalled();
    button("Удалить правило recovery.example.test");
    button("Применить правила");
  });

  it("backs out of each setup step and the release notes with Escape", async () => {
    await ui.mount(<DesktopApp />);
    await click("Мастер настройки");
    // Reopened configured setups can start at the last step.
    const wizard = document.querySelector('[data-screen="desktop-setup"]');
    if (!wizard) throw new Error("Setup wizard not open");
    const stage = wizard.querySelector("h2")?.textContent;
    if (stage === "Подключите подписку") await click("Далее", wizard);
    if (wizard.querySelector("h2")?.textContent === "Выберите сервер") await click("Проверить связь", wizard);
    present("h2", /^Проверьте подключение$/, wizard);

    await escape();
    present("h2", /^Выберите сервер$/, wizard);
    await escape();
    present("h2", /^Подключите подписку$/, wizard);
    await escape();
    button("Подключить");

    await click("Настройки", document.querySelector("nav") ?? undefined);
    await click("Что нового");
    present("h2", /Что нового/);
    await escape();
    present("h1", /^Настройки и диагностика$/);
  });
});
