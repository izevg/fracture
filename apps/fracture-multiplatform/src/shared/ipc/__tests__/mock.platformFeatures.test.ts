import { beforeEach, expect, it, vi } from "vitest";

import * as mock from "../mock";

beforeEach(() => mock.__resetMockState("wizard-first-run"));

it("accepts only the current pairing mode and closes the one-time mock session after receipt", async () => {
  const onReceived = vi.fn();
  const cleanup = await mock.onTvPairingReceived(onReceived);
  const session = await mock.startTvPairing("vk_auth");
  expect(await mock.getTvPairingStatus()).toEqual(session);
  expect(mock.__receiveMockTvPairing({ mode: "subscription", payload_kind: "url", value: "https://example.com/" })).toBe(false);

  const payload = { mode: "vk_auth", payload_kind: "vk_token", value: "mock-token" } as const;
  expect(mock.__receiveMockTvPairing(payload)).toBe(true);
  expect(onReceived).toHaveBeenCalledExactlyOnceWith(payload);
  expect(await mock.getTvPairingStatus()).toBeNull();
  cleanup();
});

it("emits download, verification, and installation before reporting up to date", async () => {
  const progress = vi.fn();
  const cleanup = await mock.onUpdateProgress(progress);
  await mock.installDesktopUpdate("2.0.0");

  const events = progress.mock.calls.map(([event]) => event);
  expect(events[0]).toMatchObject({ phase: "downloading", percent: 0 });
  expect(events).toEqual(expect.arrayContaining([expect.objectContaining({ phase: "verifying" })]));
  expect(events[events.length - 1]).toMatchObject({ phase: "installing", percent: 100 });
  expect(await mock.checkDesktopUpdate()).toEqual({ status: "up_to_date" });
  cleanup();
});
