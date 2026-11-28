import type {
  FeatureAvailability,
  FeatureScope,
  FeatureState,
  ProfileDescriptor,
  ProfileFeature,
  ProfileSecurity,
  ProfileTransport,
  SubscriptionCapabilities,
  TransportTuningProfile,
} from "@/types";

const FEATURE_SCOPE_ORDER: FeatureScope[] = [
  "server_should_support",
  "client_only",
  "client_runtime",
];

/** RU section titles for capability catalogs (M5 FeatureScope). */
export const FEATURE_SCOPE_SECTION_LABELS: Record<FeatureScope, string> = {
  server_should_support: "Зависит от подписки",
  client_only: "Настройки клиента",
  client_runtime: "Требует версию Xray",
};

/** One-sentence blurbs under each FeatureScope group title (M5.2). */
export const FEATURE_SCOPE_SECTION_BLURBS: Record<FeatureScope, string> = {
  server_should_support:
    "Эти возможности приходят из ссылки подписки — без подходящего профиля они недоступны.",
  client_only:
    "Управляются на устройстве и не требуют изменений на стороне сервера.",
  client_runtime:
    "Доступны на клиенте только при подходящей версии Xray и поддержке в профиле.",
};

export function featureScope(feature: ProfileFeature): FeatureScope {
  switch (feature) {
    case "tun_per_app":
    case "kill_switch":
    case "routing_rules":
      return "client_only";
    case "flow_vision":
    case "transport_xhttp":
    case "transport_ws":
    case "security_reality":
    case "security_tls":
      return "server_should_support";
    case "masking_finalmask_runtime":
    case "client_fragment_direct":
    case "custom_overlay":
      return "client_runtime";
  }
}

export interface FeatureScopeGroup {
  scope: FeatureScope;
  label: string;
  blurb: string;
  features: FeatureAvailability[];
}

/** Groups feature rows into three FeatureScope sections (empty scopes omitted). */
export function groupFeaturesByScope(
  features: FeatureAvailability[],
): FeatureScopeGroup[] {
  const buckets = new Map<FeatureScope, FeatureAvailability[]>();
  for (const scope of FEATURE_SCOPE_ORDER) {
    buckets.set(scope, []);
  }

  for (const entry of features) {
    const scope = featureScope(entry.feature);
    buckets.get(scope)!.push(entry);
  }

  return FEATURE_SCOPE_ORDER.flatMap((scope) => {
    const group = buckets.get(scope) ?? [];
    if (group.length === 0) {
      return [];
    }
    return [
      {
        scope,
        label: FEATURE_SCOPE_SECTION_LABELS[scope],
        blurb: FEATURE_SCOPE_SECTION_BLURBS[scope],
        features: group,
      },
    ];
  });
}

export function transportLabel(transport: ProfileTransport): string {
  switch (transport) {
    case "tcp":
      return "TCP";
    case "xhttp":
      return "XHTTP";
    case "ws":
      return "WS";
  }
}

export function securityLabel(security: ProfileSecurity): string {
  switch (security) {
    case "none":
      return "Нет";
    case "tls":
      return "TLS";
    case "reality":
      return "Reality";
  }
}

export function featureLabel(feature: ProfileFeature): string {
  switch (feature) {
    case "flow_vision":
      return "Vision";
    case "transport_xhttp":
      return "XHTTP";
    case "transport_ws":
      return "WS";
    case "security_reality":
      return "Reality";
    case "security_tls":
      return "TLS";
    case "masking_finalmask_runtime":
      return "Финал-маска";
    case "client_fragment_direct":
      return "Обход блокировок";
    case "custom_overlay":
      return "Дополнительные настройки";
    case "routing_rules":
      return "Правила маршрутизации";
    case "tun_per_app":
      return "VPN по приложениям";
    case "kill_switch":
      return "Блокировка без VPN";
  }
}

export function featureStateLabel(state: FeatureState): string {
  switch (state) {
    case "available":
      return "Доступно";
    case "disabled":
      return "Отключено";
    case "requires_permission":
      return "Нужно разрешение";
    case "requires_profile":
      return "Нужен профиль";
    case "requires_runtime":
      return "Требует версию Xray";
    case "unsupported":
      return "Не поддерживается";
  }
}

export function findProfileByTag(
  capabilities: SubscriptionCapabilities | null | undefined,
  tag: string,
): ProfileDescriptor | undefined {
  return capabilities?.profiles?.find((profile) => profile.tag === tag);
}

export function supportedProfiles(
  capabilities: SubscriptionCapabilities | null | undefined,
): ProfileDescriptor[] {
  return capabilities?.profiles?.filter((profile) => profile.supported) ?? [];
}

export function xhttpProfiles(
  capabilities: SubscriptionCapabilities | null | undefined,
): ProfileDescriptor[] {
  return supportedProfiles(capabilities).filter((profile) => profile.transport === "xhttp");
}

export function unsupportedProfiles(
  capabilities: SubscriptionCapabilities | null | undefined,
): ProfileDescriptor[] {
  return capabilities?.profiles?.filter((profile) => !profile.supported) ?? [];
}

export function getValidatedSelectedProfile(
  capabilities: SubscriptionCapabilities | null | undefined,
  selectedTag: string | null,
): ProfileDescriptor | null {
  if (!capabilities || !selectedTag) {
    return null;
  }

  const selected = findProfileByTag(capabilities, selectedTag);
  return selected?.supported ? selected : null;
}

export function getSuggestedFallbackProfile(
  capabilities: SubscriptionCapabilities | null | undefined,
): ProfileDescriptor | null {
  return supportedProfiles(capabilities)[0] ?? null;
}

/** @deprecated Use getValidatedSelectedProfile for active/selected profile display. */
export function getActiveProfile(
  capabilities: SubscriptionCapabilities | null | undefined,
  selectedTag: string | null,
): ProfileDescriptor | null {
  return getValidatedSelectedProfile(capabilities, selectedTag);
}

export function hasValidatedProfileSelection(
  capabilities: SubscriptionCapabilities | null | undefined,
  selectedTag: string | null | undefined,
): boolean {
  return getValidatedSelectedProfile(capabilities, selectedTag ?? null) !== null;
}

export function featureAvailability(
  capabilities: SubscriptionCapabilities | null | undefined,
  feature: ProfileFeature,
): FeatureAvailability | undefined {
  return capabilities?.aggregate_features?.find((entry) => entry.feature === feature);
}

export const PROFILE_OPTIONS_ORDER: TransportTuningProfile[] = [
  "off",
  "conservative",
  "xhttp_stream_up",
  "xhttp_packet_up",
  "fragment_experimental",
  "finalmask_experimental",
  "custom_json_overlay",
];

export interface TuningPresetMeta {
  label: string;
  description: string;
  requiredFeature?: ProfileFeature;
}

export const TUNING_PRESET_META: Record<TransportTuningProfile, TuningPresetMeta> = {
  off: {
    label: "Выключено (по умолчанию)",
    description: "Только параметры из подписки, без изменения сервера.",
  },
  conservative: {
    label: "Консервативный",
    description: "Безопасный режим: стабильное соединение и аккуратные сетевые настройки.",
  },
  xhttp_stream_up: {
    label: "XHTTP для видео и стримов",
    description: "Режим для длинных потоков; адрес и путь остаются из подписки.",
    requiredFeature: "transport_xhttp",
  },
  xhttp_packet_up: {
    label: "XHTTP с низкой задержкой",
    description: "Режим для быстрых запросов; путь остаётся из подписки.",
    requiredFeature: "transport_xhttp",
  },
  fragment_experimental: {
    label: "Обход блокировок (экспериментально)",
    description:
      "Дробит только локальный и обходной трафик. Проксирование по ссылкам подписки не меняется.",
    requiredFeature: "client_fragment_direct",
  },
  finalmask_experimental: {
    label: "Финал-маска (экспериментально)",
    description: "Требует более новую версию Xray; перед применением выполняется проверка конфигурации.",
    requiredFeature: "masking_finalmask_runtime",
  },
  custom_json_overlay: {
    label: "Расширенные настройки (для опытных)",
    description: "Разрешены только сетевые параметры и режим XHTTP — без смены сервера.",
    requiredFeature: "custom_overlay",
  },
};

export interface TuningPresetState {
  value: TransportTuningProfile;
  label: string;
  description: string;
  available: boolean;
  reason?: string;
  nextAction?: string;
  risky?: boolean;
}

function hasSupportedProfiles(
  capabilities: SubscriptionCapabilities | null | undefined,
): boolean {
  return supportedProfiles(capabilities).length > 0;
}

function isFeatureAvailable(
  capabilities: SubscriptionCapabilities | null | undefined,
  feature: ProfileFeature,
): boolean {
  return featureAvailability(capabilities, feature)?.state === "available";
}

function unavailableFromFeature(
  capabilities: SubscriptionCapabilities | null | undefined,
  feature: ProfileFeature,
  fallbackReason: string,
  fallbackAction: string,
): Pick<TuningPresetState, "reason" | "nextAction"> {
  const gate = featureAvailability(capabilities, feature);
  return {
    reason: gate?.reason ?? fallbackReason,
    nextAction: gate?.next_action ?? fallbackAction,
  };
}

export function getTuningPresetStates(
  capabilities: SubscriptionCapabilities | null | undefined,
): TuningPresetState[] {
  const hasSupported = hasSupportedProfiles(capabilities);
  const availableList = capabilities?.available_tuning_profiles;
  const useAvailableList = Boolean(availableList && availableList.length > 0);

  return PROFILE_OPTIONS_ORDER.map((value) => {
    const meta = TUNING_PRESET_META[value];
    const risky = value === "custom_json_overlay";
    let available = false;
    let reason: string | undefined;
    let nextAction: string | undefined;

    if (!hasSupported) {
      return {
        value,
        label: meta.label,
        description: meta.description,
        available: false,
        reason: "Сначала установите подписку с поддерживаемыми профилями",
        nextAction: "Импортировать подписку",
        risky,
      };
    }

    if (value === "off" || value === "conservative") {
      available = true;
    } else if (value === "finalmask_experimental") {
      const finalmask = featureAvailability(capabilities, "masking_finalmask_runtime");
      if (finalmask?.state === "available") {
        available = true;
      } else if (finalmask?.state === "requires_runtime") {
        available = false;
        reason = finalmask.reason ?? undefined;
        nextAction = finalmask.next_action ?? undefined;
      } else if (useAvailableList) {
        available = availableList!.includes(value);
        if (!available) {
          ({ reason, nextAction } = unavailableFromFeature(
            capabilities,
            "masking_finalmask_runtime",
            "Финал-маска недоступна для текущей версии Xray",
            "Обновите Xray",
          ));
        }
      } else {
        available = false;
        ({ reason, nextAction } = unavailableFromFeature(
          capabilities,
          "masking_finalmask_runtime",
          "Финал-маска недоступна для текущей версии Xray",
          "Обновите Xray",
        ));
      }
    } else if (value === "xhttp_stream_up" || value === "xhttp_packet_up") {
      if (useAvailableList) {
        available = availableList!.includes(value);
      } else {
        available = isFeatureAvailable(capabilities, "transport_xhttp");
      }
      if (!available) {
        ({ reason, nextAction } = unavailableFromFeature(
          capabilities,
          "transport_xhttp",
          "Нет поддерживаемого XHTTP-профиля в подписке",
          "Выберите XHTTP-профиль",
        ));
      }
    } else if (value === "fragment_experimental") {
      if (useAvailableList) {
        available = availableList!.includes(value);
      } else {
        available = isFeatureAvailable(capabilities, "client_fragment_direct");
      }
      if (!available) {
        ({ reason, nextAction } = unavailableFromFeature(
          capabilities,
          "client_fragment_direct",
          "Обход блокировок недоступен",
          "Импортируйте подписку с поддерживаемыми профилями",
        ));
      }
    } else if (value === "custom_json_overlay") {
      if (useAvailableList) {
        available = availableList!.includes(value);
      } else {
        available = isFeatureAvailable(capabilities, "custom_overlay");
      }
      if (!available) {
        ({ reason, nextAction } = unavailableFromFeature(
          capabilities,
          "custom_overlay",
          "Расширенные настройки недоступны",
          "Импортируйте подписку",
        ));
      }
    }

    return {
      value,
      label: meta.label,
      description: meta.description,
      available,
      reason,
      nextAction,
      risky,
    };
  });
}

export function profileFeatureEntries(
  capabilities: SubscriptionCapabilities,
  profile?: ProfileDescriptor,
): FeatureAvailability[] {
  const aggregate = capabilities.aggregate_features ?? [];
  if (!profile) {
    return aggregate;
  }

  const profileFeatures = new Set(profile.features ?? []);
  if (profileFeatures.size === 0) {
    return aggregate;
  }

  return aggregate.filter((entry) => profileFeatures.has(entry.feature));
}

export function applyMobilePlatformGates(
  capabilities: SubscriptionCapabilities | null | undefined,
  vpnPermissionGranted: boolean,
): SubscriptionCapabilities | null {
  if (!capabilities) {
    return null;
  }
  if (!vpnPermissionGranted) {
    return capabilities;
  }

  const next: SubscriptionCapabilities = {
    ...capabilities,
    aggregate_features: (capabilities.aggregate_features ?? []).map((entry) => {
      if (entry.feature !== "tun_per_app" && entry.feature !== "kill_switch") {
        return entry;
      }
      return {
        ...entry,
        state: "available",
        reason: null,
        next_action: null,
      };
    }),
  };

  return next;
}
