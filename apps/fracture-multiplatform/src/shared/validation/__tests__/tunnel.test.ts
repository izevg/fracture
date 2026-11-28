import { describe, expect, it } from "vitest";

import {
  DEFAULT_TUNNEL_SETTINGS,
  hasTunnelSettingsErrors,
  validateDnsServer,
  validateMtu,
  validateTunnelSettings,
} from "../validation";

describe("tunnel validation", () => {
  it.each([1280, 1500, 9000])("accepts MTU %i", (mtu) => {
    expect(validateMtu(mtu)).toBeNull();
  });

  it.each([1279, 9001, 1500.5, Number.NaN, 0])("rejects MTU %s", (mtu) => {
    expect(validateMtu(mtu)).not.toBeNull();
  });

  it("validates DNS server literals", () => {
    expect(validateDnsServer("1.1.1.1")).toBeNull();
    expect(validateDnsServer("2606:4700:4700::1111")).toBeNull();
    expect(validateDnsServer("dns.google")).not.toBeNull();
    expect(validateDnsServer("  ")).not.toBeNull();
    expect(validateDnsServer("1.1.1.256")).not.toBeNull();
  });

  it("defaults are valid", () => {
    expect(hasTunnelSettingsErrors(validateTunnelSettings(DEFAULT_TUNNEL_SETTINGS))).toBe(false);
  });

  it("reports per-entry errors for DNS and bypass CIDRs", () => {
    const errors = validateTunnelSettings({
      ...DEFAULT_TUNNEL_SETTINGS,
      dns_servers: ["1.1.1.1", "nope"],
      bypass_cidrs: ["10.0.0.0/8", "10.0.0.0/33", ""],
    });
    expect(errors.dns).toEqual([null, expect.any(String)]);
    expect(errors.bypass[0]).toBeNull();
    expect(errors.bypass[1]).not.toBeNull();
    expect(errors.bypass[2]).not.toBeNull();
    expect(hasTunnelSettingsErrors(errors)).toBe(true);
  });

  it("requires at least one DNS server", () => {
    const errors = validateTunnelSettings({ ...DEFAULT_TUNNEL_SETTINGS, dns_servers: [] });
    expect(errors.dnsList).not.toBeNull();
    expect(hasTunnelSettingsErrors(errors)).toBe(true);
  });
});

describe("DEFAULT_TUNNEL_SETTINGS", () => {
  // Source of truth: crates/proxy-core/src/config.rs TunnelSettings::default.
  it("mirrors the contract default", () => {
    expect(DEFAULT_TUNNEL_SETTINGS).toEqual({
      mtu: 1500,
      ipv6: false,
      dns_servers: ["1.1.1.1", "8.8.8.8"],
      interface_name: null,
      bypass_cidrs: [],
    });
  });
});
