import type { MacosServiceFreshnessView, MacosServiceInstallKind } from "@/types";

import { formatBuild, selectBuildMismatch } from "./selectBuildMismatch";

/** Technical install-kind label for expandable power-user details only. */
export function macosServiceInstallKindLabel(kind: MacosServiceInstallKind): string {
  switch (kind) {
    case "signed":
      return "SMAppService (signed)";
    case "unsigned_launchd":
      return "unsigned / osascript → /usr/local/bin";
    case "missing":
      return "не установлена";
    case "unknown":
      return "неизвестный способ";
  }
}

export interface MacosServiceUpgradeCopy {
  title: string;
  body: string;
  /** Technical detail for expandable «Подробнее»; not shown in the main banner. */
  detail: string;
  primaryLabel: string;
  primaryAction: "upgrade_unsigned" | "register_signed" | "open_setup_wizard";
  showSecondaryUnsigned: boolean;
  showSecondarySigned: boolean;
}

export function macosServiceUpgradeCopy(
  freshness: MacosServiceFreshnessView,
): MacosServiceUpgradeCopy {
  const installLabel = macosServiceInstallKindLabel(freshness.install_kind);
  const mismatch = selectBuildMismatch(freshness.app_build, freshness.service_build);
  if (mismatch.kind === "mismatch" && freshness.install_kind !== "missing") {
    return {
      title: "Служба устарела",
      body: `Служба собрана из другой версии (приложение ${formatBuild(mismatch.app)}, служба ${formatBuild(mismatch.service)}). Переустановите службу.`,
      detail: `Способ установки: ${installLabel}. Откройте мастер настройки, чтобы переустановить службу.`,
      primaryLabel: "Открыть мастер настройки",
      primaryAction: "open_setup_wizard",
      showSecondaryUnsigned: false,
      showSecondarySigned: false,
    };
  }

  switch (freshness.install_kind) {
    case "unsigned_launchd":
      return {
        title: "Служба устарела",
        body: "Служба устарела. Обновите, чтобы команды работали.",
        detail: `Способ установки: ${installLabel}. Бинарники в /usr/local/bin старее приложения.`,
        primaryLabel: "Обновить",
        primaryAction: "upgrade_unsigned",
        showSecondaryUnsigned: false,
        showSecondarySigned: false,
      };
    case "signed":
      return {
        title: "Служба устарела",
        body: "Служба устарела. Обновите, чтобы команды работали.",
        detail: `Способ установки: ${installLabel}. Версия службы отстаёт от приложения — перерегистрируйте фоновую службу.`,
        primaryLabel: "Обновить",
        primaryAction: "register_signed",
        showSecondaryUnsigned: false,
        showSecondarySigned: false,
      };
    case "unknown":
      return {
        title: "Служба устарела",
        body: "Служба устарела. Обновите, чтобы команды работали.",
        detail: `Способ установки: ${installLabel}. Выберите подходящий сценарий обновления или откройте мастер настройки.`,
        primaryLabel: "Открыть мастер настройки",
        primaryAction: "open_setup_wizard",
        showSecondaryUnsigned: true,
        showSecondarySigned: true,
      };
    case "missing":
      return {
        title: "Служба не установлена",
        body: "Установите службу, чтобы команды работали.",
        detail: "Привилегированная служба не найдена. Установите её через мастер настройки.",
        primaryLabel: "Открыть мастер настройки",
        primaryAction: "open_setup_wizard",
        showSecondaryUnsigned: false,
        showSecondarySigned: false,
      };
  }
}

export function shouldShowMacosServiceUpgradeBanner(
  freshness: MacosServiceFreshnessView | null | undefined,
): boolean {
  if (!freshness) {
    return false;
  }
  if (freshness.stale) {
    return true;
  }
  if (selectBuildMismatch(freshness.app_build, freshness.service_build).kind === "mismatch") {
    return true;
  }
  return freshness.install_kind === "missing";
}
