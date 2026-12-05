import { act } from "react";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterAll, beforeEach, describe, expect, it, vi } from "vitest";

import { encodeQrMatrix } from "@/design-system/neo/tv/qrMatrix";
import { MobileAppFrame } from "@/platforms/mobile/MobileApp";
import { useMobileApp } from "@/platforms/mobile/useMobileApp";
import * as ipc from "@/shared/ipc/tauri";
import * as backend from "@/shared/ipc/mock";
import { button, click, present, useUiTest, waitForUi } from "@/shared/testing/ui";
import type { TvPairingReceivedPayload, TvPairingSession } from "@/types";

vi.mock("@/shared/ipc/tauri", async (importOriginal) => {
  const native = await importOriginal<typeof ipc>();
  return {
    ...await import("@/shared/ipc/mock"),
    isTauriRuntime: () => true,
    startTvPairing: native.startTvPairing,
    stopTvPairing: native.stopTvPairing,
    onTvPairingReceived: native.onTvPairingReceived,
    installAndroidSubscription: native.installAndroidSubscription,
    completeVkLoginFromUrl: native.completeVkLoginFromUrl,
  };
});

const nativeInvoke = vi.fn<Parameters<typeof mockIPC>[0]>((command, args) => {
  if (command === "stop_tv_pairing") return backend.stopTvPairing();
  if (!args || Array.isArray(args) || args instanceof ArrayBuffer || ArrayBuffer.isView(args)) {
    throw new Error(`Missing arguments for ${command}`);
  }
  switch (command) {
    case "start_tv_pairing":
      if (args.mode === "subscription" || args.mode === "vk_auth") return backend.startTvPairing(args.mode);
      break;
    case "install_android_subscription":
      return backend.installAndroidSubscription({
        subscriptionUrl: typeof args.subscriptionUrl === "string" ? args.subscriptionUrl : undefined,
        subscriptionBody: typeof args.subscriptionBody === "string" ? args.subscriptionBody : undefined,
        port: typeof args.port === "number" ? args.port : undefined,
      });
    case "complete_vk_login_from_url":
      if (typeof args.redirectUrl === "string") return backend.completeVkLoginFromUrl(args.redirectUrl);
      break;
  }
  throw new Error(`Unhandled pairing IPC command ${command}`);
});

const url = "https://sub.example.test/tv";
const body = "vless://9b87f401-4ae5-4bb5-b751-69f6a39e9519@edge.example.test:443?security=tls#TV";
const qrSelector = 'svg[aria-label^="QR-код"]';

function TvApp() {
  return <MobileAppFrame app={useMobileApp()} navMode="tv" />;
}

function assertRenderedQr(session: TvPairingSession) {
  const svg = document.querySelector(qrSelector);
  expect(svg).toBeInstanceOf(SVGSVGElement);
  const path = svg?.querySelector("path")?.getAttribute("d") ?? "";
  const matrix = encodeQrMatrix(session.pair_url);
  expect(matrix.length).toBeGreaterThanOrEqual(21);
  expect(matrix.every((row) => row.length === matrix.length)).toBe(true);
  expect(svg?.getAttribute("viewBox")).toBe(`0 0 ${matrix.length} ${matrix.length}`);

  // Recover dark module coordinates from the actual SVG, independently of the card's renderer.
  const dark = Array.from(path.matchAll(/M(\d+) (\d+)h1v1h-1z/g), ([, column, row]) => [Number(column), Number(row)]);
  expect(dark.length).toBeGreaterThan(100);
  const cells = new Set(dark.map(([column, row]) => `${column},${row}`));
  expect(cells.size).toBe(dark.length);
  const expected = matrix.flatMap((row, y) =>
    row.flatMap((painted, x) => painted ? [`${x},${y}`] : []),
  );
  expect(cells).toEqual(new Set(expected));
  expect(session.pairing_code).toMatch(/^\d{3}-\d{3}$/);
  expect(document.body.textContent).toContain(session.pairing_code);
  expect(document.body.textContent).toContain(`http://${session.lan_ip}:${session.port}`);
}

async function activeQr() {
  await waitForUi(() => expect(document.querySelector(qrSelector)).not.toBeNull());
  const session = await backend.getTvPairingStatus();
  if (!session) throw new Error("A rendered QR must have an active pairing session");
  assertRenderedQr(session);
  return session;
}

async function receive(payload: TvPairingReceivedPayload) {
  await act(async () => {
    expect(backend.__receiveMockTvPairing(payload)).toBe(true);
  });
}

describe("TV QR pairing through the app shell", () => {
  const ui = useUiTest();

  beforeEach(() => {
    nativeInvoke.mockClear();
    mockIPC(nativeInvoke, { shouldMockEvents: true });
    backend.__resetMockState("configured-offline");
  });
  afterAll(() => {
    backend.__resetMockState("configured-offline");
    clearMocks();
  });

  async function mountTv(scenario: Parameters<typeof backend.__resetMockState>[0] = "configured-offline") {
    backend.__resetMockState(scenario);
    await backend.onTvPairingReceived((payload) => { void emit("tv-pairing-received", payload); });
    await ui.mount(<TvApp />);
  }

  it.each([
    ["url", url],
    ["body", body],
  ] as const)("installs the received %s and completes the TV setup wizard", async (payload_kind, value) => {
    const startVpn = vi.spyOn(ipc, "startAndroidVpn");
    const saveOnboarding = vi.spyOn(ipc, "saveMobileOnboarding");
    await mountTv("wizard-first-run");
    expect((await activeQr()).mode).toBe("subscription");

    await receive({ mode: "subscription", payload_kind, value });

    expect(nativeInvoke.mock.calls.filter(([command]) => command === "install_android_subscription")).toEqual([
      ["install_android_subscription", expect.objectContaining(
        payload_kind === "url" ? { subscriptionUrl: value } : { subscriptionBody: value },
      )],
    ]);
    expect(await ipc.getStoredAndroidSubscription()).toMatchObject({ source_kind: payload_kind, stored: true });
    present('[role="status"]', /Подписка сохранена/);

    await waitForUi(() => present('[aria-label="Шаг 2 из 3"]', /Разрешения/));
    const disclosure = document.querySelector("main")?.textContent?.includes("Подтвердить и настроить разрешения");
    if (disclosure) await click("Подтвердить и настроить разрешения");
    await click("Продолжить");
    present('[aria-label="Шаг 3 из 3"]', /Подключение/);

    await click("Подключить");
    await waitForUi(() => {
      button("Отключить");
      expect(document.querySelector('[aria-label="Шаг 3 из 3"]')).toBeNull();
    });
    expect(startVpn).toHaveBeenCalledOnce();
    await waitForUi(() => expect(saveOnboarding).toHaveBeenCalledWith(
      expect.objectContaining({ completed_at: expect.any(String) }),
    ));
    expect((await ipc.getMobileOnboarding()).completed_at).toEqual(expect.any(String));
    expect(document.querySelector(qrSelector)).toBeNull();
  });

  it("imports a subscription from Servers and returns to the refreshed, actionable list", async () => {
    const original = ipc.getMobileOnboarding;
    vi.spyOn(ipc, "getMobileOnboarding").mockImplementation(async () => ({
      ...await original(),
      dismissed_at: "2026-08-01T10:00:00.000Z",
    }));
    const install = vi.spyOn(ipc, "installAndroidSubscription");
    await mountTv("no-subscription");
    await click("Серверы");
    present("p", /Добавьте подписку, чтобы выбрать сервер/);

    await click("Импорт по QR с телефона");
    expect((await activeQr()).mode).toBe("subscription");
    await receive({ mode: "subscription", payload_kind: "url", value: url });

    await waitForUi(() => present("h2", /Серверы подписки \([1-9]\d*\)/));
    expect(install).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ subscriptionUrl: url }));
    expect(document.querySelector(qrSelector)).toBeNull();
    expect(document.activeElement).toBe(button("Импорт по QR с телефона"));
    await click("Подключение", document.querySelector("nav") ?? undefined);
    button("Подключить");
  });

  it("authorizes a signaling channel from Settings and refreshes its status on return", async () => {
    const start = vi.spyOn(ipc, "startTvPairing");
    const save = vi.spyOn(ipc, "completeVkLoginFromUrl");
    const token = "vk1.a.synthetic_test-token";
    await mountTv();
    await click("Настройки");
    await waitForUi(() => button("Войти по QR с телефона"));

    await click("Войти по QR с телефона");
    expect((await activeQr()).mode).toBe("vk_auth");
    expect(start).toHaveBeenCalledExactlyOnceWith("vk_auth");
    await receive({ mode: "vk_auth", payload_kind: "vk_token", value: token });

    expect(save).toHaveBeenCalledExactlyOnceWith(new URLSearchParams({ access_token: token }).toString());
    expect(nativeInvoke).toHaveBeenCalledWith("complete_vk_login_from_url", {
      redirectUrl: new URLSearchParams({ access_token: token }).toString(),
    });
    present('[role="status"]', /Авторизация сохранена/);
    await waitForUi(() => {
      expect(document.querySelector(qrSelector)).toBeNull();
      present("div", /^Авторизован(?: · ID .+)?$/);
    });
    button("Проверить канал");
  });

  it("serializes cancellation and immediate re-entry around the native singleton", async () => {
    let finishCleanup: () => void = () => { throw new Error("No cleanup requested"); };
    const nativeStop = ipc.stopTvPairing;
    const stop = vi.spyOn(ipc, "stopTvPairing").mockImplementationOnce(async () => {
      await new Promise<void>((resolve) => { finishCleanup = resolve; });
      await nativeStop();
    });
    const start = vi.spyOn(ipc, "startTvPairing");
    await mountTv();
    await click("Серверы");
    await click("Импорт по QR с телефона");
    const first = await activeQr();

    await click("Назад");
    await click("Импорт по QR с телефона");
    try {
      expect(stop).toHaveBeenCalledOnce();
      expect(start).toHaveBeenCalledOnce();
    } finally {
      await act(async () => finishCleanup());
    }

    const second = await activeQr();
    expect(second.pair_url).not.toBe(first.pair_url);
    expect(start).toHaveBeenCalledTimes(2);
    await click("Назад");
    await waitForUi(() => expect(stop).toHaveBeenCalledTimes(2));
    expect(await backend.getTvPairingStatus()).toBeNull();
  });
});
