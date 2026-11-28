import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { checkDesktopUpdate, getAutomaticUpdateChecks, installDesktopUpdate, setAutomaticUpdateChecks } from "@/shared/ipc/tauri";
import { UpdatePanel } from "..";

vi.mock("@/shared/ipc/tauri", () => ({
  checkDesktopUpdate: vi.fn(),
  getAutomaticUpdateChecks: vi.fn(),
  installDesktopUpdate: vi.fn(),
  openDesktopReleases: vi.fn(),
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
    const automaticOffer = { status: "available" as const, version: "2.0.0", notes: "", can_install: true };
    await act(async () => root.render(<UpdatePanel automaticOffer={automaticOffer} />));
    const toggle = container.querySelector<HTMLInputElement>('input[role="switch"]');
    if (!toggle) throw new Error("missing automatic update switch");

    await act(async () => toggle.click());

    expect(vi.mocked(setAutomaticUpdateChecks)).toHaveBeenCalledExactlyOnceWith(true);
    expect(container.textContent).toContain("Доступна версия 2.0.0");
    expect(check).not.toHaveBeenCalled();
  });

  it("presents inert release notes and installs only the confirmed version", async () => {
    const notes = "<img src=x onerror=alert(1)>\nПочинили соединение";
    check.mockResolvedValue({ status: "available", version: "2.0.0", notes, can_install: true });
    install.mockResolvedValue(undefined);
    await act(async () => root.render(<UpdatePanel />));

    await click("Проверить обновления");

    expect(container.textContent).toContain("Доступна версия 2.0.0");
    expect(container.querySelector("summary")?.textContent).toBe("Что изменилось");
    expect(container.querySelector("pre")?.textContent).toBe(notes);
    expect(container.querySelector("img")).toBeNull();

    await click("Скачать и установить");

    expect(container.textContent).toContain("Обновление передано установщику.");
    expect(install).toHaveBeenCalledExactlyOnceWith("2.0.0");
  });

  it("does not offer auto-install without a trusted supported package", async () => {
    check.mockResolvedValue({ status: "available", version: "2.0.0", notes: "", can_install: false });
    await act(async () => root.render(<UpdatePanel />));

    await click("Проверить обновления");

    expect(container.textContent).toContain("Для этой установки загрузите пакет на GitHub.");
    expect(button("Релизы на GitHub")?.disabled).toBe(false);
    expect(button("Скачать и установить")).toBeUndefined();
    expect(install).not.toHaveBeenCalled();
  });
});
