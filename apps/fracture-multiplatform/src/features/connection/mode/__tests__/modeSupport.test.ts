import { describe, expect, it } from "vitest";

import type { ConnectionMode } from "@/types";

import { fallbackSupportedMode, isModeSupported } from "../modeSupport";

const MACOS: ConnectionMode[] = ["proxy"];
const WINDOWS: ConnectionMode[] = ["proxy", "tunnel"];
const LINUX: ConnectionMode[] = ["tunnel"];

describe("isModeSupported", () => {
  it.each([
    ["macOS", MACOS, "proxy", true],
    ["macOS", MACOS, "tunnel", false],
    ["Windows", WINDOWS, "proxy", true],
    ["Windows", WINDOWS, "tunnel", true],
    ["Linux", LINUX, "proxy", false],
    ["Linux", LINUX, "tunnel", true],
    ["legacy service ([])", [], "proxy", true],
    ["legacy service ([])", [], "tunnel", true],
    ["missing field", undefined, "tunnel", true],
    ["null", null, "proxy", true],
  ] as const)("%s %j %s -> %s", (_name, modes, mode, expected) => {
    expect(isModeSupported(modes, mode)).toBe(expected);
  });
});

describe("fallbackSupportedMode", () => {
  it("offers the supported mode when the persisted one is not", () => {
    expect(fallbackSupportedMode(MACOS, "tunnel")).toBe("proxy");
    expect(fallbackSupportedMode(LINUX, "proxy")).toBe("tunnel");
  });
  it("is null when supported or unknown", () => {
    expect(fallbackSupportedMode(WINDOWS, "tunnel")).toBeNull();
    expect(fallbackSupportedMode([], "tunnel")).toBeNull();
    expect(fallbackSupportedMode(null, "tunnel")).toBeNull();
    expect(fallbackSupportedMode(undefined, "tunnel")).toBeNull();
  });
});
