import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  completeVkLoginFromUrl,
  getVkAuthStatus,
  logoutVk,
  openVkAuthInBrowser,
  startVkLogin,
  testVkTurnCredentials,
} from "@/shared/ipc/tauri";
import {
  INITIAL_RELAY_AUTH_STATE,
  isRelayAuthBusy,
  reduceRelayAuth,
  RelayAuthPanel,
} from "..";

vi.mock("@/shared/ipc/tauri", () => ({
  getVkAuthStatus: vi.fn(),
  startVkLogin: vi.fn(),
  openVkAuthInBrowser: vi.fn(),
  completeVkLoginFromUrl: vi.fn(),
  logoutVk: vi.fn(),
  testVkTurnCredentials: vi.fn(),
}));

describe("reduceRelayAuth", () => {
  it("transitions through load, login, test, logout, and failure states cleanly", () => {
    expect(isRelayAuthBusy(INITIAL_RELAY_AUTH_STATE)).toBe(true);

    const loaded = reduceRelayAuth(INITIAL_RELAY_AUTH_STATE, {
      type: "loaded",
      status: { connected: false },
    });
    expect(loaded.phase).toBe("ready");
    expect(isRelayAuthBusy(loaded)).toBe(false);
    expect(loaded.status.connected).toBe(false);

    const signingIn = reduceRelayAuth(loaded, { type: "login_start" });
    expect(signingIn.phase).toBe("signing_in");
    expect(isRelayAuthBusy(signingIn)).toBe(true);

    const loggedIn = reduceRelayAuth(signingIn, {
      type: "login_done",
      status: { connected: true, user_id: "777", expires_at: 9_999_999 },
    });
    expect(loggedIn.phase).toBe("ready");
    expect(loggedIn.status.connected).toBe(true);
    expect(loggedIn.status.user_id).toBe("777");
    expect(loggedIn.error).toBeNull();

    const testing = reduceRelayAuth(loggedIn, { type: "test_start" });
    expect(testing.phase).toBe("testing");
    expect(isRelayAuthBusy(testing)).toBe(true);

    const tested = reduceRelayAuth(testing, {
      type: "test_done",
      result: {
        server_count: 2,
        primary_address: "192.0.2.10:3478",
        ttl_secs: 3600,
      },
    });
    expect(tested.phase).toBe("ready");
    expect(tested.lastTest?.server_count).toBe(2);
    expect(tested.lastTest?.primary_address).toBe("192.0.2.10:3478");

    const testFailed = reduceRelayAuth(testing, {
      type: "test_failed",
      message: "ICE signaling unavailable",
    });
    expect(testFailed.phase).toBe("ready");
    expect(testFailed.lastTest).toBeNull();
    expect(testFailed.error).toBe("ICE signaling unavailable");

    const loggingOut = reduceRelayAuth(tested, { type: "logout_start" });
    expect(loggingOut.phase).toBe("signing_out");
    expect(isRelayAuthBusy(loggingOut)).toBe(true);

    const loggedOut = reduceRelayAuth(loggingOut, {
      type: "logout_done",
      status: { connected: false },
    });
    expect(loggedOut.phase).toBe("ready");
    expect(loggedOut.status.connected).toBe(false);
    expect(loggedOut.lastTest).toBeNull();

    const loadFailed = reduceRelayAuth(INITIAL_RELAY_AUTH_STATE, {
      type: "load_failed",
      message: "IPC unreachable",
    });
    expect(loadFailed.phase).toBe("ready");
    expect(loadFailed.error).toBe("IPC unreachable");

    const loginFailed = reduceRelayAuth(signingIn, {
      type: "login_failed",
      message: "Cancelled",
    });
    expect(loginFailed.phase).toBe("ready");
    expect(loginFailed.error).toBe("Cancelled");

    const logoutFailed = reduceRelayAuth(loggingOut, {
      type: "logout_failed",
      message: "Disk error",
    });
    expect(logoutFailed.phase).toBe("ready");
    expect(logoutFailed.error).toBe("Disk error");
  });
});

describe("RelayAuthPanel", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.resetAllMocks();
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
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

  it("signs in, tests the ICE signaling channel, and signs out", async () => {
    vi.mocked(getVkAuthStatus).mockResolvedValue({ connected: false });
    vi.mocked(startVkLogin).mockResolvedValue({
      connected: true,
      user_id: "424242",
      expires_at: 2_000_000_000,
    });
    vi.mocked(testVkTurnCredentials).mockResolvedValue({
      server_count: 2,
      primary_address: "198.51.100.7:3478",
      ttl_secs: 3600,
    });
    vi.mocked(logoutVk).mockResolvedValue({ connected: false });

    await act(async () => root.render(<RelayAuthPanel />));
    expect(container.querySelector("h2")?.textContent).toBe("Сигнальный канал ICE");
    expect(container.textContent).toContain("Использует авторизованный ICE-сигналинг для резервного маршрута.");
    expect(container.textContent).toContain("Требуется вход");

    await click("Авторизоваться");
    expect(startVkLogin).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Авторизован");
    expect(container.textContent).toContain("424242");

    await click("Проверить канал");
    expect(testVkTurnCredentials).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Готов");
    expect(container.textContent).toContain("198.51.100.7:3478");

    await click("Выйти");
    expect(logoutVk).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Требуется вход");
    expect(container.textContent).not.toContain("198.51.100.7:3478");
  });

  it("renders alert text when login or the channel check fails", async () => {
    vi.mocked(getVkAuthStatus).mockResolvedValue({ connected: false });
    vi.mocked(startVkLogin).mockRejectedValue(new Error("Авторизация отменена"));

    await act(async () => root.render(<RelayAuthPanel />));
    await click("Авторизоваться");

    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toBe("Авторизация отменена");
  });

  it("supports browser login flow by opening browser and completing from redirect URL", async () => {
    vi.mocked(getVkAuthStatus).mockResolvedValue({ connected: false });
    vi.mocked(openVkAuthInBrowser).mockResolvedValue("https://oauth.vk.ru/authorize?client_id=7793118");
    vi.mocked(completeVkLoginFromUrl).mockResolvedValue({
      connected: true,
      user_id: "777000",
      expires_at: 2_000_000_000,
    });

    await act(async () => root.render(<RelayAuthPanel />));
    await click("Через браузер");
    expect(openVkAuthInBrowser).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Браузер использует существующий сеанс, если вы уже вошли.");
    expect(container.textContent).not.toMatch(/\b(?:VK|VK Calls|Telemost|TURN|SFU)\b/i);

    const input = container.querySelector<HTMLInputElement>(
      'input[aria-label="Адрес страницы после входа"]',
    );
    if (!input) throw new Error("missing browser redirect input");
    const setter = Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )?.set;
    await act(async () => {
      setter?.call(
        input,
        "https://oauth.vk.ru/blank.html#access_token=vk1.a.test&user_id=777000",
      );
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });

    await click("Сохранить вход");
    expect(completeVkLoginFromUrl).toHaveBeenCalledWith(
      "https://oauth.vk.ru/blank.html#access_token=vk1.a.test&user_id=777000",
    );
    expect(container.textContent).toContain("Авторизован");
    expect(container.textContent).toContain("777000");
  });
});
