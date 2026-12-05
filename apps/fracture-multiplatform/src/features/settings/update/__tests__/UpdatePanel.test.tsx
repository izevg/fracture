import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { checkDesktopUpdate, getAutomaticUpdateChecks, installDesktopUpdate, openExternalUrl, setAutomaticUpdateChecks } from "@/shared/ipc/tauri";
import { UpdatePanel } from "..";

vi.mock("@/shared/ipc/tauri", () => ({
  checkDesktopUpdate: vi.fn(),
  getAutomaticUpdateChecks: vi.fn(),
  installDesktopUpdate: vi.fn(),
  openDesktopReleases: vi.fn(),
  openExternalUrl: vi.fn(),
  setAutomaticUpdateChecks: vi.fn(),
}));

const check = vi.mocked(checkDesktopUpdate);
const install = vi.mocked(installDesktopUpdate);

describe("desktop updates", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.resetAllMocks();
    vi.mocked(getAutomaticUpdateChecks).mockResolvedValue(false);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  function button(name: string): HTMLButtonElement | undefined {
    return Array.from(container.querySelectorAll("button")).find(
      (element) => element.textContent === name,
    );
  }

  async function click(name: string) {
    const element = button(name);
    if (!element || element.disabled) {
      throw new Error(`Cannot click ${name}`);
    }
    await act(async () => element.click());
  }

  it("saves explicit consent for automatic checks and displays an automatic offer without a new request", async () => {
    vi.mocked(setAutomaticUpdateChecks).mockResolvedValue(undefined);
    const automaticOffer = { status: "available" as const, version: "2.0.0", notes: "", can_install: true, staged: false };
    await act(async () => root.render(<UpdatePanel automaticOffer={automaticOffer} />));
    const toggle = container.querySelector<HTMLInputElement>('input[role="switch"]');
    if (!toggle) throw new Error("missing automatic update switch");

    await act(async () => toggle.click());

    expect(vi.mocked(setAutomaticUpdateChecks)).toHaveBeenCalledExactlyOnceWith(true);
    expect(container.textContent).toContain("Доступна версия 2.0.0");
    expect(check).not.toHaveBeenCalled();
  });

  it("renders GitHub release notes as structured, safe content", async () => {
    const notes = [
      "## Что нового",
      "",
      "- Улучшено **соединение** с `Fracture`.",
      "- ~~Известная ошибка~~ исправлена.",
      "",
      "[Исправление](https://github.com/izevg/fracture/issues/12)",
      "[Недопустимый адрес](javascript:alert%281%29)",
      "[Относительный адрес](/internal)",
      "[Незащищённый адрес](http://example.com/)",
      "",
      "![Снимок экрана](https://example.invalid/tracking.png)",
      "",
      "<img src=x onerror=alert(1)>",
    ].join("\n");
    check.mockResolvedValue({ status: "available", version: "2.0.0", notes, can_install: true, staged: false });
    await act(async () => root.render(<UpdatePanel />));

    await click("Проверить обновления");
    const summary = container.querySelector("summary");
    if (!summary) throw new Error("missing release notes disclosure");
    await act(async () => summary.click());

    expect(container.querySelector("details")?.open).toBe(true);
    expect(container.querySelector("h4")?.textContent).toBe("Что нового");
    expect(container.querySelectorAll("ul > li")).toHaveLength(2);
    expect(container.querySelector("li > strong")?.textContent).toBe("соединение");
    expect(container.querySelector("code")?.textContent).toBe("Fracture");
    expect(container.querySelector("del")?.textContent).toBe("Известная ошибка");
    const links = container.querySelectorAll<HTMLButtonElement>('[role="link"]');
    expect(links).toHaveLength(1);
    expect(links[0]?.textContent).toBe("Исправление");
    vi.mocked(openExternalUrl).mockResolvedValue(undefined);
    await act(async () => links[0]?.click());
    expect(openExternalUrl).toHaveBeenCalledExactlyOnceWith("https://github.com/izevg/fracture/issues/12");
    expect(container.querySelector("a[target]")).toBeNull();
    expect(container.textContent).toContain("Недопустимый адрес");
    expect(container.textContent).toContain("Относительный адрес");
    expect(container.textContent).toContain("Незащищённый адрес");
    expect(container.textContent).toContain("Снимок экрана");
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).not.toContain("<img");
  });

  it("installs only the version shown in the offer", async () => {
    check.mockResolvedValue({ status: "available", version: "2.0.0", notes: "", can_install: true, staged: false });
    install.mockResolvedValue(undefined);
    await act(async () => root.render(<UpdatePanel />));

    await click("Проверить обновления");

    await click("Скачать и установить");

    expect(container.textContent).toContain("Обновление передано установщику.");
    expect(install).toHaveBeenCalledExactlyOnceWith("2.0.0");
  });

  it("does not offer auto-install without a trusted supported package", async () => {
    check.mockResolvedValue({ status: "available", version: "2.0.0", notes: "", can_install: false, staged: false });
    await act(async () => root.render(<UpdatePanel />));

    await click("Проверить обновления");

    expect(container.textContent).toContain("Для этой установки загрузите пакет на GitHub.");
    expect(button("Релизы на GitHub")?.disabled).toBe(false);
    expect(button("Скачать и установить")).toBeUndefined();
    expect(install).not.toHaveBeenCalled();
  });

  it("installs a staged update without prompting the user to download it again", async () => {
    check.mockResolvedValue({ status: "available", version: "2.0.0", notes: "", can_install: true, staged: true });
    install.mockResolvedValue(undefined);
    await act(async () => root.render(<UpdatePanel />));

    await click("Проверить обновления");
    expect(button("Скачать и установить")).toBeUndefined();
    await click("Установить и перезапустить");

    expect(install).toHaveBeenCalledExactlyOnceWith("2.0.0");
  });

  it.each([
    { error: "disconnect_failed", isAndroid: false, message: "Не удалось отключить Fracture" },
    { error: "permission_required", isAndroid: true, message: "Разрешите Fracture устанавливать приложения" },
    { error: "permission_required", isAndroid: false, message: "Проверьте права записи в папку установки" },
    { error: "service_update_required", isAndroid: false, message: "Сначала установите системный сервис" },
  ])("keeps the verified update ready to retry after $error", async ({ error, isAndroid, message }) => {
    vi.spyOn(console, "warn").mockImplementationOnce(() => undefined);
    check.mockResolvedValue({ status: "available", version: "2.0.0", notes: "", can_install: true, staged: false });
    install.mockRejectedValueOnce(error).mockResolvedValueOnce(undefined);
    await act(async () => root.render(<UpdatePanel isAndroid={isAndroid} />));

    await click("Проверить обновления");
    await click("Скачать и установить");

    expect(container.querySelector('[role="status"]')?.textContent).toContain(message);
    expect(button("Скачать и установить")).toBeUndefined();
    await click("Установить и перезапустить");
    expect(install.mock.calls).toEqual([["2.0.0"], ["2.0.0"]]);
  });

  it("requires a new download when verification invalidates the staged package", async () => {
    vi.spyOn(console, "warn").mockImplementationOnce(() => undefined);
    check.mockResolvedValue({ status: "available", version: "2.0.0", notes: "", can_install: true, staged: true });
    install.mockRejectedValueOnce("invalid_asset").mockResolvedValueOnce(undefined);
    await act(async () => root.render(<UpdatePanel />));

    await click("Проверить обновления");
    await click("Установить и перезапустить");

    expect(container.querySelector('[role="status"]')?.textContent).toContain("Файл обновления не прошёл проверку.");
    expect(container.textContent).not.toContain("Пакет скачан и проверен.");
    expect(button("Установить и перезапустить")).toBeUndefined();
    await click("Скачать и установить");
    expect(install.mock.calls).toEqual([["2.0.0"], ["2.0.0"]]);
  });
});
