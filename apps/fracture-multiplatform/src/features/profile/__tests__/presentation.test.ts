import { describe, expect, it } from "vitest";

import { actionableUnavailableCopy } from "@/shared/copy/emptyStates";
import {
  FEATURE_SCOPE_SECTION_BLURBS,
  FEATURE_SCOPE_SECTION_LABELS,
  featureLabel,
  featureScope,
  featureStateLabel,
  getTuningPresetStates,
  getValidatedSelectedProfile,
  groupFeaturesByScope,
  supportedProfiles,
  TUNING_PRESET_META,
} from "@/features/profile/presentation";
import type { FeatureAvailability, SubscriptionCapabilities } from "@/types";

const tcpRealityCapabilities: SubscriptionCapabilities = {
  supported_profile_count: 1,
  unsupported_profile_count: 1,
  profiles: [
    {
      tag: "proxy-reality-1",
      display_name: "Reality Node",
      protocol: "vless",
      transport: "tcp",
      security: "reality",
      supported: true,
      features: ["security_reality", "flow_vision"],
    },
    {
      tag: "proxy-grpc-1",
      display_name: "gRPC Node",
      protocol: "vless",
      transport: "tcp",
      security: "tls",
      supported: false,
      features: [],
    },
  ],
  aggregate_features: [
    {
      feature: "transport_xhttp",
      state: "requires_profile",
      reason: "no supported profile provides TransportXhttp",
      next_action: "select an xhttp profile",
      source: "subscription",
    },
    {
      feature: "masking_finalmask_runtime",
      state: "requires_runtime",
      reason: "Finalmask requires Xray 1.8.0 or newer",
      next_action: "update xray runtime",
      source: "runtime",
    },
  ],
};

describe("profilePresentation", () => {
  it("getValidatedSelectedProfile returns profile by tag when supported", () => {
    const active = getValidatedSelectedProfile(tcpRealityCapabilities, "proxy-reality-1");

    expect(active?.tag).toBe("proxy-reality-1");
    expect(active?.supported).toBe(true);
  });

  it("getValidatedSelectedProfile returns null when selected tag is unsupported", () => {
    const active = getValidatedSelectedProfile(tcpRealityCapabilities, "proxy-grpc-1");

    expect(active).toBeNull();
  });

  it("getValidatedSelectedProfile returns null when tag is missing", () => {
    expect(getValidatedSelectedProfile(tcpRealityCapabilities, null)).toBeNull();
  });

  it("supportedProfiles filters unsupported profiles", () => {
    const profiles = supportedProfiles(tcpRealityCapabilities);

    expect(profiles).toHaveLength(1);
    expect(profiles[0]?.tag).toBe("proxy-reality-1");
    expect(profiles.every((profile) => profile.supported)).toBe(true);
  });

  it("getTuningPresetStates marks xhttp presets unavailable without transport_xhttp", () => {
    const states = getTuningPresetStates(tcpRealityCapabilities);
    const xhttpStream = states.find((state) => state.value === "xhttp_stream_up");
    const xhttpPacket = states.find((state) => state.value === "xhttp_packet_up");

    expect(xhttpStream?.available).toBe(false);
    expect(xhttpPacket?.available).toBe(false);
    expect(xhttpStream?.reason).toBeTruthy();
    expect(xhttpPacket?.reason).toBeTruthy();
  });

  it("getTuningPresetStates marks finalmask unavailable when requires_runtime", () => {
    const states = getTuningPresetStates(tcpRealityCapabilities);
    const finalmask = states.find((state) => state.value === "finalmask_experimental");

    expect(finalmask?.available).toBe(false);
    expect(finalmask?.reason).toContain("Finalmask requires Xray");
    expect(finalmask?.nextAction).toBeTruthy();
  });

  it("maps tuning preset unavailable reasons through actionableUnavailableCopy", () => {
    const states = getTuningPresetStates(tcpRealityCapabilities);
    const xhttpStream = states.find((state) => state.value === "xhttp_stream_up");
    const copy = actionableUnavailableCopy(xhttpStream?.reason, xhttpStream?.nextAction);

    expect(copy.reason).toBe("В подписке нет профиля с нужной возможностью");
    expect(copy.nextAction).toBe("Выберите XHTTP-профиль");
  });

  it("featureScope maps client / server / runtime categories", () => {
    expect(featureScope("flow_vision")).toBe("server_should_support");
    expect(featureScope("tun_per_app")).toBe("client_only");
    expect(featureScope("masking_finalmask_runtime")).toBe("client_runtime");
  });

  it("user-facing tuning and feature labels avoid overlay/IPC jargon", () => {
    const banned = /\b(IPC|overlay|outbound|sockopt)\b/i;
    for (const meta of Object.values(TUNING_PRESET_META)) {
      expect(meta.label).not.toMatch(banned);
      expect(meta.description).not.toMatch(banned);
    }
    expect(featureLabel("custom_overlay")).not.toMatch(banned);
    expect(featureLabel("client_fragment_direct")).not.toMatch(banned);
    expect(featureStateLabel("requires_runtime")).toBe("Требует версию Xray");
  });

  it("groupFeaturesByScope returns three labeled sections", () => {
    const features: FeatureAvailability[] = [
      {
        feature: "flow_vision",
        state: "available",
        source: "profile",
      },
      {
        feature: "tun_per_app",
        state: "requires_permission",
        source: "platform",
      },
      {
        feature: "masking_finalmask_runtime",
        state: "requires_runtime",
        source: "runtime",
      },
      {
        feature: "kill_switch",
        state: "requires_permission",
        source: "platform",
      },
    ];

    const groups = groupFeaturesByScope(features);

    expect(groups).toHaveLength(3);
    expect(groups.map((group) => group.scope)).toEqual([
      "server_should_support",
      "client_only",
      "client_runtime",
    ]);
    expect(groups.map((group) => group.label)).toEqual([
      FEATURE_SCOPE_SECTION_LABELS.server_should_support,
      FEATURE_SCOPE_SECTION_LABELS.client_only,
      FEATURE_SCOPE_SECTION_LABELS.client_runtime,
    ]);
    expect(groups.map((group) => group.blurb)).toEqual([
      FEATURE_SCOPE_SECTION_BLURBS.server_should_support,
      FEATURE_SCOPE_SECTION_BLURBS.client_only,
      FEATURE_SCOPE_SECTION_BLURBS.client_runtime,
    ]);
    for (const group of groups) {
      expect(group.blurb.trim().length).toBeGreaterThan(0);
      expect(group.blurb).not.toMatch(/\b(IPC|overlay|sockopt)\b/i);
    }
    expect(groups[0]?.features.map((f) => f.feature)).toEqual(["flow_vision"]);
    expect(groups[1]?.features.map((f) => f.feature)).toEqual([
      "tun_per_app",
      "kill_switch",
    ]);
    expect(groups[2]?.features.map((f) => f.feature)).toEqual([
      "masking_finalmask_runtime",
    ]);
  });
});
