import type { MacosServiceFreshnessView, MacosServiceInstallKind } from "@/types";

import { formatBuild, selectBuildMismatch } from "./selectBuildMismatch";

export function macosServiceInstallKindLabel(kind: MacosServiceInstallKind): string {
  switch (kind) {
    case "signed": return "SMAppService";
    case "unsigned_launchd": return "LaunchDaemon";
    case "missing": return "Не установлена";
    case "unknown": return "Неизвестно";
  }
}

export function macosServiceUpgradeCopy(freshness: MacosServiceFreshnessView) {
  const mismatch = selectBuildMismatch(freshness.app_build, freshness.service_build);
  const versions = mismatch.kind === "mismatch"
    ? `Приложение ${formatBuild(mismatch.app)} · Служба ${formatBuild(mismatch.service)}`
    : `Приложение ${formatBuild(freshness.app_build)}`;
  return {
    title: "Служба устарела",
    body: "Fracture перезапустит службу и восстановит активное подключение.",
    detail: `${versions} · ${macosServiceInstallKindLabel(freshness.install_kind)}`,
  };
}

export function shouldShowMacosServiceUpgradeBanner(
  freshness: MacosServiceFreshnessView | null | undefined,
): boolean {
  return Boolean(freshness && freshness.install_kind !== "missing" && (
    freshness.stale || selectBuildMismatch(freshness.app_build, freshness.service_build).kind === "mismatch"
  ));
}
