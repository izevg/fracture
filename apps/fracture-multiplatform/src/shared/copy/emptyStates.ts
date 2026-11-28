import type { SubscriptionCapabilities } from "@/types";

export type SubscriptionEmptyKind = "no_subscription" | "no_supported_profiles";

export type EmptyPlatform = "desktop" | "mobile";

export interface EmptyContentCta {
  label: string;
}

export interface SubscriptionEmptyContent {
  title: string;
  description: string;
  primaryCta: EmptyContentCta;
  secondaryCta?: EmptyContentCta;
}

export interface NoSupportedProfilesContent {
  title: string;
  description: string;
  diagnosticsHint: string;
}

export interface ActionableUnavailableCopy {
  reason: string;
  nextAction: string | null;
}

const REASON_MAP: ReadonlyArray<[RegExp, string]> = [
  [/^import a subscription with supported profiles$/i, "Импортируйте подписку с поддерживаемыми профилями"],
  [/^import subscription$/i, "Сначала установите подписку"],
  [/^requires at least one supported profile$/i, "Нужен хотя бы один поддерживаемый профиль"],
  [/^routing rules require an active subscription$/i, "Правила маршрутизации требуют активной подписки"],
  [/^requires platform vpn permission$/i, "Нужно разрешение VPN на устройстве"],
  [/^no supported profile provides /i, "В подписке нет профиля с нужной возможностью"],
  [/^finalmask requires xray\s+(.+)$/i, "Финал-маска требует Xray версии $1"],
  [/^finalmask requires xray/i, "Финал-маска требует более новую версию Xray"],
  [/^unsupported transport/i, "Транспорт не поддерживается"],
  [/invalid (uuid|pbk|sid)/i, "Некорректные параметры профиля"],
  [/^selected profile is no longer available/i, "Выбранный профиль больше недоступен"],
];

const NEXT_ACTION_MAP: ReadonlyArray<[RegExp, string]> = [
  [/^select a profile that supports this feature$/i, "Выберите подходящий профиль"],
  [/^import subscription$/i, "Импортировать подписку"],
  [/^update xray runtime$/i, "Обновите Xray"],
  [/^grant vpn permission$/i, "Подтвердите разрешение VPN"],
  [/^select an? xhttp profile$/i, "Выберите XHTTP-профиль"],
  [/^transport tuning preset .* is not available/i, "Этот пресет недоступен для текущей подписки"],
];

const TECHNICAL_ERROR_RE =
  /\b(IPC|serde|deserialize|invoke|timeout|ECONN|ENOENT|os error)\b/i;

function mapByPatterns(
  value: string | null | undefined,
  patterns: ReadonlyArray<[RegExp, string]>,
): string | null {
  if (!value?.trim()) {
    return null;
  }
  const trimmed = value.trim();
  for (const [pattern, mapped] of patterns) {
    if (!pattern.test(trimmed)) {
      continue;
    }
    // Templates with $1… expand captures; plain strings replace the whole reason.
    if (/\$\d/.test(mapped)) {
      return trimmed.replace(pattern, mapped);
    }
    return mapped;
  }
  return trimmed;
}

/** Softens raw service/IPC errors for toasts; leaves localized copy intact. */
export function friendlyServiceError(error: unknown): string {
  const raw = String(error ?? "").trim();
  if (!raw) {
    return "Не удалось выполнить действие. Попробуйте ещё раз.";
  }
  if (TECHNICAL_ERROR_RE.test(raw)) {
    return "Не удалось связаться со службой. Перезапустите приложение.";
  }
  return raw;
}

export function actionableUnavailableCopy(
  rawReason?: string | null,
  rawNextAction?: string | null,
): ActionableUnavailableCopy {
  const reason =
    mapByPatterns(rawReason, REASON_MAP) ??
    rawReason?.trim() ??
    "Настройка сейчас недоступна";
  const nextAction =
    mapByPatterns(rawNextAction, NEXT_ACTION_MAP) ??
    (rawNextAction?.trim() ? rawNextAction.trim() : null);

  return { reason, nextAction };
}

export function subscriptionEmptyContent(
  kind: SubscriptionEmptyKind,
  platform: EmptyPlatform = "desktop",
): SubscriptionEmptyContent {
  if (kind === "no_supported_profiles") {
    return {
      title: "Нет поддерживаемых профилей",
      description:
        "Подписка загружена, но ни один профиль не поддерживается на этой платформе. Проверьте диагностику ниже или обновите подписку у провайдера.",
      primaryCta: { label: "Обновить подписку" },
      secondaryCta: { label: "Открыть мастер настройки" },
    };
  }

  const mobileHint =
    platform === "mobile"
      ? " На Android URL подписки — самый быстрый способ начать."
      : "";

  return {
    title: "Добавьте подписку",
    description: `Для подключения нужна VLESS-подписка. Вставьте URL от провайдера — ссылки vless://, Reality, XHTTP и WS будут автоматически разобраны и проверены через Xray.${mobileHint}`,
    primaryCta: { label: "Вставить URL подписки" },
    secondaryCta: { label: "Импортировать файл" },
  };
}

export function noSupportedProfilesContent(
  capabilities: SubscriptionCapabilities | null | undefined,
): NoSupportedProfilesContent {
  const skipped = capabilities?.skipped_errors?.length ?? 0;
  const unsupported =
    capabilities?.unsupported_profile_count ??
    capabilities?.profiles?.filter((profile) => !profile.supported).length ??
    0;
  const total = capabilities?.profiles?.length ?? skipped + unsupported;

  let diagnosticsHint =
    "Сейчас поддерживаются VLESS-профили с Reality, TLS, XHTTP и WS. Проверьте формат ссылок у провайдера.";
  if (skipped > 0) {
    diagnosticsHint = `Пропущено ссылок: ${skipped}. Откройте диагностику ниже — там причины для каждой строки подписки.`;
  } else if (unsupported > 0) {
    diagnosticsHint = `Неподдерживаемых профилей: ${unsupported} из ${total || unsupported}. Выберите другую подписку или профиль у провайдера.`;
  }

  return {
    title: "Нет поддерживаемых профилей",
    description:
      "Импорт прошёл, но активировать соединение нельзя: в подписке нет профилей, совместимых с этим клиентом.",
    diagnosticsHint,
  };
}

export function routingScreenSummary(
  whitelistCount: number,
  bypassCount: number,
): string {
  return `Белый список: ${whitelistCount} ${ruleCountLabel(whitelistCount)} · Обход: ${bypassCount} ${ruleCountLabel(bypassCount)}`;
}

function ruleCountLabel(count: number): string {
  const mod10 = count % 10;
  const mod100 = count % 100;
  if (mod10 === 1 && mod100 !== 11) {
    return "правило";
  }
  if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) {
    return "правила";
  }
  return "правил";
}
