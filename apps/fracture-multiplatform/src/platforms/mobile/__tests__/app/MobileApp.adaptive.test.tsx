import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("sonner", () => ({
  toast: { error: vi.fn(), success: vi.fn(), info: vi.fn(), warning: vi.fn() },
}));
vi.mock("@/shared/ipc/tauri", async () => import("@/shared/ipc/mock"));

import { MobileAppFrame } from "@/platforms/mobile/MobileApp";
import { useMobileApp, type MobileScreenId } from "@/platforms/mobile/useMobileApp";
import * as api from "@/shared/ipc/tauri";
import { __receiveMockTvPairing, __resetMockState } from "@/shared/ipc/mock";

function Harness({ screen, tv = true }: { screen: MobileScreenId; tv?: boolean }) {
  const app = useMobileApp({ screen, overlay: null, explicit: true });
  return <MobileAppFrame app={app} navMode={tv ? "tv" : "bottom"} />;
}

describe("adaptive mobile screens", () => {
  let container: HTMLElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    localStorage.clear();
    __resetMockState("connected");
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.restoreAllMocks();
  });

  async function render(screen: MobileScreenId, tv = true) {
    await act(async () => root.render(<Harness screen={screen} tv={tv} />));
  }

  async function click(label: string, target: ParentNode = container) {
    const button = [...target.querySelectorAll("button")].find((candidate) => candidate.textContent?.trim() === label);
    if (!button) throw new Error(`Missing button: ${label}`);
    await act(async () => button.click());
  }

  it("shows system permissions from Settings and returns there on Android Back", async () => {
    await render("advanced", false);
    await click("Система");
    await click("Разрешения Android");
    expect(container.textContent).toContain("Разрешения системы");
    expect(container.textContent).toContain("Уведомления");

    await act(async () => { expect(window.__fractureBack?.()).toBe("handled"); });
    expect(container.querySelector('[data-nav="bottom"]')).not.toBeNull();
    expect(container.textContent).toContain("Настройки");
  });

  it("opens an available update, shows its changelog, and hides the skipped notice", async () => {
    const offer = await api.checkDesktopUpdate();
    expect(offer.status).toBe("available");
    vi.spyOn(api, "getDesktopUpdateNotice").mockResolvedValue(offer);
    await render("advanced", false);
    await click("Доступно обновление 2.0.0");
    expect(container.textContent).toContain("Доступно обновление Fracture v2.0.0");

    await click("Полный список");
    expect(container.textContent).toContain("Что нового в Fracture v2.0.0");
    await click("К обновлению");
    await click("Пропустить эту версию");
    expect(container.textContent).not.toContain("Доступно обновление 2.0.0");
  });

  it.each([
    { kind: "url", value: "https://subscription.example.test/list", field: "subscriptionUrl" },
    { kind: "body", value: "example subscription contents", field: "subscriptionBody" },
  ] as const)("imports a $kind handed off by a phone on TV", async ({ kind, value, field }) => {
    const install = vi.spyOn(api, "installAndroidSubscription");
    await render("subscriptions");
    await click("Импорт по QR с телефона");
    expect(container.textContent).toContain("Ожидаем передачу с телефона");
    expect(container.querySelector("textarea")).toBeNull();

    await act(async () => {
      expect(__receiveMockTvPairing({ mode: "subscription", payload_kind: kind, value })).toBe(true);
    });
    expect(install).toHaveBeenCalledWith(expect.objectContaining({ [field]: value }));
    await act(async () => new Promise<void>((resolve) => setTimeout(resolve, 1000)));
    expect(container.textContent).toContain("Импорт по QR с телефона");
  });

  it("saves a paired authorization token and refreshes the adapter status", async () => {
    const complete = vi.spyOn(api, "completeVkLoginFromUrl");
    await render("advanced");
    await click("Войти по QR с телефона");
    expect(container.querySelector("textarea")).toBeNull();

    await act(async () => {
      expect(__receiveMockTvPairing({ mode: "vk_auth", payload_kind: "vk_token", value: "fixture-token" })).toBe(true);
    });
    expect(complete).toHaveBeenCalledWith("access_token=fixture-token");
    await act(async () => new Promise<void>((resolve) => setTimeout(resolve, 1000)));
    expect(container.textContent).toContain("Авторизован");
  });

  it("routes the TV wizard through QR and permissions without rendering a textarea", async () => {
    __resetMockState("wizard-first-run");
    await api.saveMobileOnboarding({ vpn_disclosure_accepted_at: "2026-12-05T12:00:00Z" });
    await render("setup-wizard");
    expect(container.textContent).toContain("Передайте подписку с телефона");
    expect(container.querySelector("textarea")).toBeNull();

    await act(async () => {
      expect(__receiveMockTvPairing({ mode: "subscription", payload_kind: "body", value: "fixture body" })).toBe(true);
    });
    await act(async () => new Promise<void>((resolve) => setTimeout(resolve, 1000)));
    expect(container.textContent).toContain("Разрешения Android TV");
    expect(container.textContent).not.toContain("Уведомления");
    expect(container.querySelector("textarea")).toBeNull();
  });

  it("renders TV routing and the preset chooser without textareas", async () => {
    await render("routing");
    expect(container.textContent).toContain("Приложения напрямую");
    expect(container.querySelector("textarea")).toBeNull();

    await click("Серверы");
    await click("Выбрать пресет");
    expect(document.body.querySelector('[role="dialog"]')).not.toBeNull();
    expect(document.body.querySelector("textarea")).toBeNull();
  });
});
