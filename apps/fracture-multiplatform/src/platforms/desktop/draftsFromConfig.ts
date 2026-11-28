import { DEFAULT_TUNNEL_SETTINGS } from "@/shared/validation/validation";
import type {
  AppConfig,
  NetworkDraft,
  SubscriptionDraft,
  TransportTuningConfig,
  TunnelSettings,
} from "@/types";

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

export function subscriptionDraftFromConfig(config: AppConfig): SubscriptionDraft {
  if (config.subscription_source?.type === "local_file") {
    return {
      sourceType: "local_file",
      url: "",
      localFile: config.subscription_source.path,
    };
  }
  if (config.subscription_source?.type === "inline") {
    return {
      sourceType: "local_file",
      url: "",
      localFile: "",
    };
  }
  return {
    sourceType: "url",
    url:
      config.subscription_source?.type === "url"
        ? config.subscription_source.url
        : "",
    localFile: "",
  };
}

export interface ConfigDrafts {
  network: NetworkDraft;
  subscription: SubscriptionDraft;
  tuning: TransportTuningConfig;
  tunnel: TunnelSettings;
}

/** Pure projection of a loaded config into the editable desktop drafts. */
export function draftsFromConfig(config: AppConfig): ConfigDrafts {
  return {
    network: {
      local_port: config.local_port,
      managed_network_services: config.managed_network_services,
      manage_winhttp: config.manage_winhttp,
    },
    subscription: subscriptionDraftFromConfig(config),
    tuning: clone(config.transport_tuning ?? { profile: "off", custom_overlay: null }),
    tunnel: clone(config.tunnel ?? DEFAULT_TUNNEL_SETTINGS),
  };
}
