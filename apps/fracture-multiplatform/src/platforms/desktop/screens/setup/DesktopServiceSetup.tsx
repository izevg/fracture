import { useState } from "react";
import { AlertTriangle, ExternalLink, Shield } from "lucide-react";
import { toast } from "sonner";

import { NeoBadge, NeoButton, NeoPanel } from "@/design-system/neo";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { shouldShowMacosServiceUpgradeBanner } from "@/shared/platform/macosServiceUpgrade";
import type { BuildInfo } from "@/types";

export type DesktopServiceSetupProps = Pick<DesktopAppState,
  | "isMac" | "isWin" | "busy" | "macosDaemon" | "macosServiceFreshness"
  | "registerMacosDaemon" | "installUnsignedMacosDaemon" | "upgradeMacosService"
  | "openMacosLoginItems" | "openWindowsServices" | "openLogs"
  | "retryBootstrap" | "handleUnregisterMacosDaemon"
> & {
  ready: boolean;
  error: string | null;
  appBuild?: BuildInfo | null;
  serviceBuild?: BuildInfo | null;
  embedded?: boolean;
};

export function DesktopServiceSetup({
  isMac, isWin, busy, ready, error, macosDaemon, macosServiceFreshness, appBuild, serviceBuild,
  registerMacosDaemon, installUnsignedMacosDaemon, upgradeMacosService, openMacosLoginItems,
  openWindowsServices, openLogs, retryBootstrap, handleUnregisterMacosDaemon, embedded,
}: DesktopServiceSetupProps) {
  const [openedSettings, setOpenedSettings] = useState(false);
  const stale = isMac && shouldShowMacosServiceUpgradeBanner(macosServiceFreshness);
  const approval = isMac && macosDaemon?.status === "requires_approval";
  const missing = isMac && (macosDaemon?.status === "not_registered" || macosDaemon?.status === "not_found");
  const title = stale ? "Обновите системный сервис" : ready ? "Системный сервис работает" : "Настройте системный сервис";
  const appVersion = appBuild?.version ?? macosServiceFreshness?.app_build.version;
  const serviceVersion = serviceBuild?.version ?? macosServiceFreshness?.service_build?.version;

  const execute = async (operation: () => void | Promise<void>) => {
    try {
      await operation();
    } catch (error) {
      console.warn("[fracture] service setup action failed", error);
      toast.error("Не удалось выполнить действие службы.");
    }
  };
  const openSettings = async () => {
    await (isMac ? openMacosLoginItems() : openWindowsServices());
    setOpenedSettings(true);
  };

  return (
    <NeoPanel elevated={!embedded} className="mx-auto grid w-full max-w-[650px] gap-4 p-5 md:p-6">
      <header className="grid gap-2">
        <Shield aria-hidden className="size-7 text-primary-fixed" />
        <h2 className="font-display text-headline-lg-mobile">{title}</h2>
        <p className="text-sm text-on-surface-variant">Сервис Fracture управляет системным подключением и восстанавливает настройки сети при отключении.</p>
        {(stale || missing) && <p className="text-sm text-on-surface-variant">macOS может запросить права администратора.</p>}
      </header>

      <table className="w-full rounded-lg bg-surface-container-low text-left text-sm">
        <tbody className="divide-y divide-outline-variant/35">
          <tr><th scope="row" className="px-3 py-3 font-medium">Приложение</th><td className="px-3 py-3 font-mono">{appVersion ?? "—"}</td></tr>
          <tr>
            <th scope="row" className="px-3 py-3 font-medium">Системный сервис</th>
            <td className="px-3 py-3">
              <span className="font-mono">{serviceVersion ?? "—"}</span>
              {stale && <NeoBadge className="ml-2 text-error">Требуется обновление</NeoBadge>}
            </td>
          </tr>
        </tbody>
      </table>

      {(error || approval) && (
        <div role="alert" className="grid gap-2 rounded-lg border border-error/45 bg-error-container/15 p-4">
          <p className="flex items-center gap-2 font-semibold text-error"><AlertTriangle aria-hidden className="size-4" />
            {approval ? "Требуется подтверждение в macOS" : "Не удалось выполнить действие системного сервиса"}
          </p>
          {error && <p className="break-words font-mono text-xs text-on-surface-variant">{error}</p>}
          {isMac && <NeoButton variant="secondary" className="justify-self-start" disabled={busy} onClick={() => void execute(openSettings)}>
            Открыть Login Items <ExternalLink aria-hidden className="size-4" />
          </NeoButton>}
        </div>
      )}

      <div className="flex flex-wrap gap-2">
        {approval && !openedSettings ? null : stale ? (
          <NeoButton disabled={busy} onClick={() => void execute(upgradeMacosService)}>{busy ? "Обновление…" : "Обновить службу"}</NeoButton>
        ) : missing ? (
          <NeoButton disabled={busy} onClick={() => void execute(installUnsignedMacosDaemon)}>Установить службу</NeoButton>
        ) : !ready && isWin && !openedSettings ? (
          <NeoButton disabled={busy} onClick={() => void execute(openSettings)}>Открыть службы Windows</NeoButton>
        ) : null}
        <NeoButton variant="secondary" disabled={busy} onClick={() => void execute(retryBootstrap)}>Проверить снова</NeoButton>
        <NeoButton variant="ghost" disabled={busy} onClick={() => void execute(openLogs)}>Открыть логи</NeoButton>
      </div>

      <details className="border-t border-outline-variant/35 text-sm text-on-surface-variant">
        <summary className="neo-focus-ring min-h-11 cursor-pointer content-center">Сведения и диагностика</summary>
        {macosDaemon && <p className="mb-2">{macosDaemon.message}</p>}
        {!isMac && !isWin && <p>Служба устанавливается вместе с DEB или RPM.</p>}
        {missing && <NeoButton variant="ghost" disabled={busy} onClick={() => void execute(registerMacosDaemon)}>Зарегистрировать подписанную службу</NeoButton>}
        {isMac && macosDaemon?.status === "enabled" && (
          <NeoButton variant="ghost" disabled={busy} onClick={() => void execute(handleUnregisterMacosDaemon)}>Снять регистрацию</NeoButton>
        )}
      </details>
    </NeoPanel>
  );
}
