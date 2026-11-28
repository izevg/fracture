import { describe, expect, it } from "vitest";

import type {
  AndroidVpnState,
  AndroidVpnStatus,
  MobileRuntimeView,
  StatusView,
} from "@/types";

import {
  androidConnectionPhase,
  connectionPhaseLabel,
  isConnectionActivePhase,
  desktopConnectionPhase,
  isTelemetryActive,
  togglePolicy,
  type ConnectionPhase,
} from "@/shared/connection/phase";
import { DEFAULT_MIXED_PORT } from "@/shared/constants";

function desktopStatus(partial: {
  label?: StatusView["label"];
  recovery?: StatusView["recovery_hint"];
  running?: boolean;
  listening?: boolean;
  proxyEnabled?: boolean;
  userProxy?: boolean;
  xrayFound?: boolean;
}): StatusView {
  return {
    label: partial.label ?? "disabled",
    recovery_hint: partial.recovery ?? "none",
    snapshot: {
      service: {
        state: "running",
        subscription: {
          last_update: null,
          profile_count: 1,
          last_error: null,
          capabilities: undefined,
        },
      },
      engine: {
        running: partial.running ?? false,
        listening: partial.listening ?? false,
        port: DEFAULT_MIXED_PORT,
        xray_bin_found: partial.xrayFound ?? true,
      },
      proxy: {
        enabled: partial.proxyEnabled ?? false,
        user_proxy_enabled: partial.userProxy ?? false,
        winhttp_enabled: false,
      },
    },
  };
}

function androidStatus(state: AndroidVpnState): AndroidVpnStatus {
  return {
    state,
    listening: state === "connected",
    seq: 1,
    session_id: "s1",
  };
}

const readyRuntime: MobileRuntimeView = {
  platform: "android",
  vpn_phase: "experimental",
  xray_integration: "gomobile_aar_preferred",
  message: "",
  setup_steps: [],
};

const missingRuntime: MobileRuntimeView = {
  ...readyRuntime,
  vpn_phase: "not_available",
};

describe("desktopConnectionPhase", () => {
  it("maps snapshot flags to every connectionPhase", () => {
    const cases: Array<[ConnectionPhase, Parameters<typeof desktopConnectionPhase>[0]]> = [
      ["idle", {
        status: desktopStatus({}),
        hasSubscription: true,
        hasValidatedProfile: true,
      }],
      ["idle", {
        // Steady stale: user wants on, service proxy off, engine stopped. No overlay → idle.
        status: desktopStatus({ userProxy: true }),
        hasSubscription: true,
        hasValidatedProfile: true,
      }],
      ["connecting", {
        status: desktopStatus({ running: true, proxyEnabled: true }),
        hasSubscription: true,
        hasValidatedProfile: true,
      }],
      ["connected", {
        status: desktopStatus({
          label: "connected",
          running: true,
          listening: true,
          proxyEnabled: true,
        }),
        hasSubscription: true,
        hasValidatedProfile: true,
      }],
      ["reconnecting", {
        status: desktopStatus({ recovery: "recovering", running: true }),
        hasSubscription: true,
        hasValidatedProfile: true,
      }],
      ["reconnecting", {
        // Proxy applied, engine gone, no error: auto-restart; Stop stays enabled.
        status: desktopStatus({ proxyEnabled: true }),
        hasSubscription: true,
        hasValidatedProfile: true,
      }],
      ["error", {
        status: desktopStatus({ label: "error" }),
        hasSubscription: true,
        hasValidatedProfile: true,
      }],
      ["blocked", {
        status: desktopStatus({}),
        hasSubscription: false,
        hasValidatedProfile: true,
      }],
      ["blocked", {
        status: desktopStatus({ xrayFound: false }),
        hasSubscription: true,
        hasValidatedProfile: true,
      }],
    ];

    for (const [expected, input] of cases) {
      expect(desktopConnectionPhase(input), expected).toBe(expected);
    }
  });

  it("never derives disconnecting or preparing from the snapshot alone", () => {
    for (const userProxy of [false, true]) {
      for (const proxyEnabled of [false, true]) {
        for (const running of [false, true]) {
          const phase = desktopConnectionPhase({
            status: desktopStatus({ userProxy, proxyEnabled, running }),
            hasSubscription: true,
            hasValidatedProfile: true,
          });
          expect(phase).not.toBe("disconnecting");
          expect(phase).not.toBe("preparing");
        }
      }
    }
  });

  it("proxy on + engine stopped + xray binary missing is blocked, not reconnecting", () => {
    const phase = desktopConnectionPhase({
      status: desktopStatus({ proxyEnabled: true, running: false, xrayFound: false }),
      hasSubscription: true,
      hasValidatedProfile: true,
    });
    expect(phase).toBe("blocked");
    expect(isTelemetryActive(phase)).toBe(false);
  });

  it("reconnecting (proxy on, engine stopped) keeps Stop enabled", () => {
    const phase = desktopConnectionPhase({
      status: desktopStatus({ proxyEnabled: true }),
      hasSubscription: true,
      hasValidatedProfile: true,
    });
    expect(togglePolicy(phase, true)).toEqual({ disabled: false, intent: "stop" });
  });

  it("keeps Stop available when already connected even without a profile", () => {
    const phase = desktopConnectionPhase({
      status: desktopStatus({
        label: "connected",
        running: true,
        listening: true,
        proxyEnabled: true,
      }),
      hasSubscription: true,
      hasValidatedProfile: false,
    });
    expect(phase).toBe("connected");
    expect(togglePolicy(phase, true)).toEqual({ disabled: false, intent: "stop" });
  });

  it("uses Disconnect intent on error while system proxy is still enabled", () => {
    const phase = desktopConnectionPhase({
      status: desktopStatus({ label: "error", proxyEnabled: true }),
      hasSubscription: true,
      hasValidatedProfile: true,
    });
    expect(phase).toBe("error");
    expect(togglePolicy(phase, true)).toEqual({ disabled: false, intent: "stop" });
  });
});

describe("androidConnectionPhase", () => {
  const states: AndroidVpnState[] = [
    "disconnected",
    "preparing",
    "connecting",
    "connected",
    "reconnecting",
    "disconnecting",
    "permission_denied",
    "permission_required",
    "revoked",
    "another_vpn_active",
    "no_subscription",
    "xray_runtime_missing",
    "error",
  ];

  it("maps every AndroidVpnState", () => {
    const expected: Record<AndroidVpnState, ConnectionPhase> = {
      disconnected: "idle",
      preparing: "preparing",
      connecting: "connecting",
      connected: "connected",
      reconnecting: "reconnecting",
      disconnecting: "disconnecting",
      permission_denied: "blocked",
      permission_required: "blocked",
      revoked: "blocked",
      another_vpn_active: "blocked",
      no_subscription: "blocked",
      xray_runtime_missing: "blocked",
      error: "error",
    };
    for (const state of states) {
      expect(
        androidConnectionPhase({
          vpnStatus: androidStatus(state),
          runtime: readyRuntime,
          hasSubscription: true,
          hasValidatedProfile: true,
        }),
      ).toBe(expected[state]);
    }
  });

  it("blocks when runtime is missing", () => {
    expect(
      androidConnectionPhase({
        vpnStatus: androidStatus("disconnected"),
        runtime: missingRuntime,
        hasSubscription: true,
        hasValidatedProfile: true,
      }),
    ).toBe("blocked");
  });
});

describe("togglePolicy + labels", () => {
  it("blocked keeps Stop available while the OS proxy is on", () => {
    expect(togglePolicy("blocked", true)).toEqual({ disabled: false, intent: "stop" });
    expect(togglePolicy("blocked", false)).toEqual({ disabled: true, intent: "start" });
  });

  it("enables Stop during preparing/connecting/reconnecting and disables disconnecting", () => {
    expect(togglePolicy("preparing")).toEqual({ disabled: false, intent: "stop" });
    expect(togglePolicy("connecting")).toEqual({ disabled: false, intent: "stop" });
    expect(togglePolicy("reconnecting")).toEqual({ disabled: false, intent: "stop" });
    expect(togglePolicy("disconnecting")).toEqual({ disabled: true, intent: "stop" });
  });

  it("labels every phase in Russian", () => {
    const phases: ConnectionPhase[] = [
      "idle",
      "preparing",
      "connecting",
      "connected",
      "reconnecting",
      "disconnecting",
      "error",
      "blocked",
    ];
    for (const phase of phases) {
      expect(connectionPhaseLabel(phase).length).toBeGreaterThan(0);
    }
  });

  it("keeps telemetry active only for connected and reconnecting", () => {
    expect(isTelemetryActive("connected")).toBe(true);
    expect(isTelemetryActive("reconnecting")).toBe(true);
    expect(isTelemetryActive("connecting")).toBe(false);
    expect(isTelemetryActive("idle")).toBe(false);
  });

  it("treats every live or transitional phase as an active connection", () => {
    for (const phase of [
      "preparing",
      "connecting",
      "connected",
      "reconnecting",
      "disconnecting",
    ] as const) {
      expect(isConnectionActivePhase(phase)).toBe(true);
    }
    for (const phase of ["idle", "error", "blocked"] as const) {
      expect(isConnectionActivePhase(phase)).toBe(false);
    }
  });
});
