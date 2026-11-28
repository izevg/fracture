import { describe, expect, it } from "vitest";

import {
  connectedToast,
  connectErrorMessage,
  unsupportedModeNotice,
} from "@/platforms/desktop/state/connectNotices";

describe("connectErrorMessage (kind only)", () => {
  it("unsupported -> per-mode copy, ignoring message text", () => {
    const err = { kind: "unsupported", message: "totally different words" };
    expect(connectErrorMessage(err, "tunnel")).toContain("Туннель недоступен");
    expect(connectErrorMessage(err, "proxy")).toContain("не поддерживается");
  });
  it("egress_unreachable -> fixed copy", () => {
    expect(connectErrorMessage({ kind: "egress_unreachable", message: "x" }, "proxy")).toBe(
      "Сервер недоступен: соединение не прошло проверку, системный прокси не включён",
    );
  });
  it("message text alone never selects the copy", () => {
    const msg = connectErrorMessage(new Error("egress_unreachable unsupported"), "proxy");
    expect(msg).not.toContain("Туннель недоступен");
    expect(msg).not.toContain("Сервер недоступен");
  });
});

describe("unsupportedModeNotice", () => {
  it("shows a switch when persisted mode is unsupported", () => {
    expect(unsupportedModeNotice(["proxy"], "tunnel")).toEqual({
      mode: "tunnel",
      fallback: "proxy",
    });
  });
  it("is null for supported or legacy", () => {
    expect(unsupportedModeNotice(["proxy", "tunnel"], "tunnel")).toBeNull();
    expect(unsupportedModeNotice([], "tunnel")).toBeNull();
  });
});

describe("connectedToast", () => {
  it("names the effective mode", () => {
    expect(connectedToast("tunnel")).toBe("Туннель включён");
    expect(connectedToast("proxy")).toBe("Прокси включён");
  });
});
