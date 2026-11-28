import type {
  AndroidPermissionStatus,
  AndroidStoredSubscriptionView,
  AndroidVpnStatus,
  MobileRuntimeView,
  OnboardingPersistence,
} from "@/types";

import {
  getDesktopFixture,
  resolveMockScenario,
  tcpRealityCapabilities,
  type MockScenario,
} from "./desktop";

export interface MobileFixture {
  scenario: MockScenario;
  runtime: MobileRuntimeView;
  onboarding: OnboardingPersistence;
  permissionStatus: AndroidPermissionStatus;
  vpnStatus: AndroidVpnStatus;
  storedSubscription: AndroidStoredSubscriptionView | null;
}

const runtimeOk: MobileRuntimeView = {
  platform: "android",
  vpn_phase: "experimental",
  xray_integration: "gomobile_aar_preferred",
  message: "ok",
  setup_steps: [
    {
      id: "vpn_permission",
      title: "Разрешение VPN",
      description: "Системное разрешение на VPN-профиль",
      status: "complete",
      recommended: true,
      action: "vpn_settings",
    },
  ],
};

const permissionReady: AndroidPermissionStatus = {
  sdk_version: 34,
  notifications_enabled: true,
  battery_optimization_ignored: true,
};

function storedFromDesktop(scenario: MockScenario): AndroidStoredSubscriptionView | null {
  const desktop = getDesktopFixture(scenario);
  const tag = desktop.config.selected_profile_tag ?? null;
  const caps = desktop.config.subscription_metadata.capabilities;
  if (!desktop.config.subscription_source) {
    return null;
  }
  return {
    preview: {
      profile_count: desktop.config.subscription_metadata.profile_count,
      inbound_tag: "socks-in",
      inbound_protocol: "socks",
      skipped_errors: [],
      capabilities: caps ?? tcpRealityCapabilities,
      selected_profile_tag: tag,
      profile_selection_notice: null,
    },
    port: desktop.config.local_port,
    source_kind: "url",
    capabilities: caps ?? tcpRealityCapabilities,
    selected_profile_tag: tag,
    profile_selection_notice: null,
    stored: true,
  };
}

export function getMobileFixture(scenario: MockScenario): MobileFixture {
  const desktop = getDesktopFixture(scenario);

  switch (scenario) {
    case "connected":
      return {
        scenario,
        runtime: runtimeOk,
        onboarding: desktop.config.onboarding ?? {
          completed_at: "2026-08-01T10:00:00.000Z",
        },
        permissionStatus: permissionReady,
        vpnStatus: {
          state: "connected",
          message: null,
          active_outbound: "proxy-reality-1",
          listening: true,
        },
        storedSubscription: storedFromDesktop(scenario),
      };
    /** Sub + profile ready, VPN disconnected, onboarding not completed — M1 auto-complete DoD. */
    case "configured-offline":
      return {
        scenario,
        runtime: runtimeOk,
        onboarding: {
          completed_at: null,
          dismissed_at: null,
          wizard_step: "connect",
          vpn_disclosure_accepted_at: "2026-08-01T09:55:00.000Z",
        },
        permissionStatus: permissionReady,
        vpnStatus: {
          state: "disconnected",
          message: null,
          active_outbound: null,
          listening: false,
        },
        storedSubscription: storedFromDesktop(scenario),
      };
    case "no-subscription":
      return {
        scenario,
        runtime: runtimeOk,
        onboarding: {
          completed_at: null,
          dismissed_at: null,
          wizard_step: "subscription",
        },
        permissionStatus: permissionReady,
        vpnStatus: {
          state: "no_subscription",
          message: "Подписка не установлена",
          active_outbound: null,
          listening: false,
        },
        storedSubscription: null,
      };
    case "wizard-first-run":
      return {
        scenario,
        runtime: runtimeOk,
        onboarding: {
          completed_at: null,
          dismissed_at: null,
          wizard_step: "welcome",
          vpn_disclosure_accepted_at: null,
        },
        permissionStatus: {
          sdk_version: 34,
          notifications_enabled: false,
          battery_optimization_ignored: false,
        },
        vpnStatus: {
          state: "permission_required",
          message: "Требуется разрешение VPN",
          active_outbound: null,
          listening: false,
        },
        storedSubscription: null,
      };
    case "reconnecting":
      return {
        scenario,
        runtime: runtimeOk,
        onboarding: desktop.config.onboarding ?? {
          completed_at: "2026-08-01T10:00:00.000Z",
        },
        permissionStatus: permissionReady,
        vpnStatus: {
          state: "reconnecting",
          message: "Переподключение…",
          active_outbound: "proxy-reality-1",
          listening: false,
        },
        storedSubscription: storedFromDesktop(scenario),
      };
    case "error":
      return {
        scenario,
        runtime: {
          ...runtimeOk,
          message: "mock runtime error",
        },
        onboarding: desktop.config.onboarding ?? {},
        permissionStatus: permissionReady,
        vpnStatus: {
          state: "error",
          message: "Mock VPN error",
          active_outbound: null,
          listening: false,
        },
        storedSubscription: storedFromDesktop(scenario),
      };
  }
}

export { resolveMockScenario, type MockScenario };
