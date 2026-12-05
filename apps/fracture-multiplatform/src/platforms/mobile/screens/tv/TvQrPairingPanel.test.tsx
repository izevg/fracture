import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/shared/ipc/tauri", async () => import("@/shared/ipc/mock"));

import * as api from "@/shared/ipc/tauri";
import { __resetMockState } from "@/shared/ipc/mock";
import type { TvPairingSession } from "@/types";
import { TvQrPairingPanel } from "./TvQrPairingPanel";

describe("TV pairing screen lifecycle", () => {
  let root: Root;
  let container: HTMLElement;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    __resetMockState("wizard-first-run");
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.restoreAllMocks();
  });

  function render() {
    return act(async () => {
      root.render(
        <StrictMode>
          <TvQrPairingPanel mode="subscription" onReceive={async () => true} onComplete={vi.fn()} />
        </StrictMode>,
      );
    });
  }

  it("closes a session that finishes starting after the panel closed", async () => {
    let finishStart: (session: TvPairingSession) => void = () => undefined;
    const start = vi.spyOn(api, "startTvPairing").mockImplementation(() => new Promise((resolve) => {
      finishStart = resolve;
    }));
    const stop = vi.spyOn(api, "stopTvPairing");

    await render();
    expect(start).toHaveBeenCalledTimes(1);
    await act(async () => root.render(null));
    await act(async () => finishStart({
      mode: "subscription", pair_url: "http://192.0.2.2:8080/pair", lan_ip: "192.0.2.2",
      port: 8080, pairing_code: "123-456", expires_at_unix: Date.now() / 1000 + 300,
    }));
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("retries after the LAN address is unavailable", async () => {
    const start = vi.spyOn(api, "startTvPairing").mockRejectedValueOnce(new Error("LAN unavailable"));
    await render();
    expect(container.textContent).toContain("Локальный адрес недоступен");

    const retry = [...container.querySelectorAll("button")].find((button) => button.textContent?.trim() === "Повторить");
    expect(retry).toBeTruthy();
    await act(async () => retry?.click());

    expect(start).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Ожидаем передачу с телефона");
  });
});
