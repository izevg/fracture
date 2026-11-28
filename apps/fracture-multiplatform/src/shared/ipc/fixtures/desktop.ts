import type {
  AppConfig,
  OnboardingPersistence,
  StatusView,
  SubscriptionCapabilities,
  SubscriptionMetadata,
} from "@/types";
import { DEFAULT_MIXED_PORT } from "@/shared/constants";

export type MockScenario =
  | "connected"
  | "configured-offline"
  | "no-subscription"
  | "wizard-first-run"
  | "reconnecting"
  | "error";

export const MOCK_SCENARIOS: MockScenario[] = [
  "connected",
  "configured-offline",
  "no-subscription",
  "wizard-first-run",
  "reconnecting",
  "error",
];

export const tcpRealityCapabilities: SubscriptionCapabilities = {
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

const emptyCapabilities: SubscriptionCapabilities = {
  supported_profile_count: 0,
  unsupported_profile_count: 0,
  profiles: [],
  aggregate_features: [],
};

function subscriptionMetadata(
  overrides: Partial<SubscriptionMetadata> = {},
): SubscriptionMetadata {
  return {
    last_update: "2026-08-10T12:00:00.000Z",
    profile_count: 2,
    last_error: null,
    capabilities: tcpRealityCapabilities,
    profile_selection_notice: null,
    ...overrides,
  };
}

function onboardingComplete(): OnboardingPersistence {
  return {
    completed_at: "2026-08-01T10:00:00.000Z",
    dismissed_at: null,
    wizard_step: "complete",
    vpn_disclosure_accepted_at: "2026-08-01T09:55:00.000Z",
  };
}

function onboardingFresh(): OnboardingPersistence {
  return {
    completed_at: null,
    dismissed_at: null,
    wizard_step: "welcome",
    vpn_disclosure_accepted_at: null,
  };
}

function baseConfig(overrides: Partial<AppConfig> = {}): AppConfig {
  return {
    local_port: DEFAULT_MIXED_PORT,
    subscription_source: {
      type: "url",
      url: "https://example.com/sub",
    },
    subscription_metadata: subscriptionMetadata(),
    managed_network_services: [],
    manage_winhttp: true,
    whitelist: [],
    bypass: [],
    xray_config_path: null,
    subscription_url_path: null,
    transport_tuning: { profile: "off", custom_overlay: null },
    selected_profile_tag: "proxy-reality-1",
    onboarding: onboardingComplete(),
    ...overrides,
  };
}

function statusView(label: StatusView["label"], connected: boolean): StatusView {
  return {
    label,
    snapshot: {
      service: {
        state: label === "error" ? "error" : "running",
        last_error: label === "error" ? "mock engine error" : null,
        subscription: subscriptionMetadata({
          profile_count: connected || label !== "error" ? 2 : 0,
        }),
      },
      engine: {
        running: connected,
        listening: connected,
        port: DEFAULT_MIXED_PORT,
        active_outbound: connected ? "proxy-reality-1" : null,
        last_error: label === "error" ? "mock engine error" : null,
        xray_bin_found: true,
        xray_version: "1.8.24",
      },
      proxy: {
        enabled: connected,
        user_proxy_enabled: connected,
        winhttp_enabled: connected,
        last_error: null,
      },
    },
    recovery_hint: label === "error" ? "restart_engine" : "none",
    recovery_message: label === "error" ? "Mock error scenario" : null,
  };
}

export interface DesktopFixture {
  scenario: MockScenario;
  config: AppConfig;
  status: StatusView;
}

export function getDesktopFixture(scenario: MockScenario): DesktopFixture {
  switch (scenario) {
    case "connected":
      return {
        scenario,
        config: baseConfig(),
        status: statusView("connected", true),
      };
    /** Sub + profile ready, proxy OFF, onboarding not completed — M1 auto-complete DoD. */
    case "configured-offline":
      return {
        scenario,
        config: baseConfig({
          onboarding: onboardingFresh(),
        }),
        status: statusView("disabled", false),
      };
    case "no-subscription":
      return {
        scenario,
        config: baseConfig({
          subscription_source: null,
          subscription_metadata: subscriptionMetadata({
            profile_count: 0,
            capabilities: emptyCapabilities,
            last_update: null,
          }),
          selected_profile_tag: null,
          onboarding: onboardingFresh(),
        }),
        status: {
          label: "disabled",
          snapshot: {
            service: {
              state: "running",
              subscription: subscriptionMetadata({
                profile_count: 0,
                capabilities: emptyCapabilities,
                last_update: null,
              }),
            },
            engine: {
              running: false,
              listening: false,
              port: DEFAULT_MIXED_PORT,
              active_outbound: null,
              xray_bin_found: true,
            },
            proxy: {
              enabled: false,
              user_proxy_enabled: false,
              winhttp_enabled: false,
            },
          },
          recovery_hint: "none",
        },
      };
    case "wizard-first-run":
      return {
        scenario,
        config: baseConfig({
          subscription_source: null,
          subscription_metadata: subscriptionMetadata({
            profile_count: 0,
            capabilities: emptyCapabilities,
            last_update: null,
          }),
          selected_profile_tag: null,
          onboarding: onboardingFresh(),
        }),
        status: statusView("disabled", false),
      };
    case "reconnecting":
      return {
        scenario,
        config: baseConfig(),
        status: {
          ...statusView("disabled", false),
          label: "disabled",
          recovery_hint: "recovering",
          recovery_message: "Переподключение…",
          snapshot: {
            ...statusView("disabled", false).snapshot,
            engine: {
              ...statusView("disabled", false).snapshot.engine,
              running: true,
              listening: false,
              active_outbound: "proxy-reality-1",
            },
            proxy: {
              enabled: true,
              user_proxy_enabled: true,
              winhttp_enabled: true,
            },
          },
        },
      };
    case "error":
      return {
        scenario,
        config: baseConfig({
          subscription_metadata: subscriptionMetadata({
            last_error: "mock subscription error",
          }),
        }),
        status: statusView("error", false),
      };
  }
}

export function resolveMockScenario(raw: string | null | undefined): MockScenario {
  if (raw && (MOCK_SCENARIOS as string[]).includes(raw)) {
    return raw as MockScenario;
  }
  return "connected";
}
