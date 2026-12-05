import { expect, it, vi } from "vitest";
import type { EventCallback } from "@tauri-apps/api/event";

import type { TvPairingReceivedPayload, UpdateProgressEvent } from "@/types";

import * as api from "../tauri";

const { invoke, listen } = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke, isTauri: () => true }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));

it("sends the platform commands and passes through the typed event payloads", async () => {
  const cleanup = vi.fn();
  listen.mockResolvedValue(cleanup);
  await api.startTvPairing("vk_auth");
  await api.stopTvPairing();
  await api.getTvPairingStatus();
  await api.openMacosSettings("login_items");
  await api.getDesktopPermissionsStatus();
  await api.openExternalUrl("https://example.com/releases/2");
  expect(invoke.mock.calls).toEqual([
    ["start_tv_pairing", { mode: "vk_auth" }],
    ["stop_tv_pairing"],
    ["get_tv_pairing_status"],
    ["open_macos_settings", { pane: "login_items" }],
    ["get_desktop_permissions_status"],
    ["open_external_url", { url: "https://example.com/releases/2" }],
  ]);
  await expect(api.openExternalUrl("https://user:secret@example.com/")).rejects.toThrow("Invalid external URL");
  await expect(api.openExternalUrl("http://example.com/")).rejects.toThrow("Invalid external URL");
  expect(invoke).toHaveBeenCalledTimes(6);

  const received = vi.fn();
  expect(await api.onTvPairingReceived(received)).toBe(cleanup);
  const pairingListener: EventCallback<TvPairingReceivedPayload> = listen.mock.calls[0]?.[1];
  const pairing: TvPairingReceivedPayload = { mode: "vk_auth", payload_kind: "vk_token", value: "fixture" };
  expect(listen.mock.calls[0]?.[0]).toBe("tv-pairing-received");
  pairingListener({ event: "tv-pairing-received", id: 1, payload: pairing });
  expect(received).toHaveBeenCalledExactlyOnceWith(pairing);

  const progress = vi.fn();
  expect(await api.onUpdateProgress(progress)).toBe(cleanup);
  const updateListener: EventCallback<UpdateProgressEvent> = listen.mock.calls[1]?.[1];
  const event: UpdateProgressEvent = { phase: "downloading", downloaded_bytes: 1, total_bytes: null, percent: null };
  expect(listen.mock.calls[1]?.[0]).toBe("desktop-update-progress");
  updateListener({ event: "desktop-update-progress", id: 2, payload: event });
  expect(progress).toHaveBeenCalledExactlyOnceWith(event);
});
