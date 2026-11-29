import { useState } from "react";
import { toast } from "sonner";

import { NeoButton, NeoPanel } from "@/design-system/neo";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { shouldShowMacosServiceUpgradeBanner } from "@/shared/platform/macosServiceUpgrade";

export type DesktopServiceSetupProps = Pick<DesktopAppState,
  | "isMac" | "isWin" | "busy" | "macosDaemon" | "macosServiceFreshness"
  | "registerMacosDaemon" | "installUnsignedMacosDaemon" | "upgradeMacosService"
  | "openMacosLoginItems" | "openWindowsServices" | "openLogs"
  | "retryBootstrap" | "handleUnregisterMacosDaemon"
> & { ready: boolean; error: string | null };

interface ServiceAction {
  description: string;
  label: string;
  run: () => void | Promise<void>;
}

export function DesktopServiceSetup(props: DesktopServiceSetupProps) {
  const [openedSystemSettings, setOpenedSystemSettings] = useState(false);
  const {
    isMac, isWin, busy, ready, error, macosDaemon, macosServiceFreshness,
    registerMacosDaemon, installUnsignedMacosDaemon, upgradeMacosService,
    openMacosLoginItems, openWindowsServices, openLogs, retryBootstrap,
    handleUnregisterMacosDaemon,
  } = props;

  const openSettings = async (open: () => Promise<void>) => {
    await open();
    setOpenedSystemSettings(true);
  };
  const execute = (run: () => void | Promise<void>) => {
    void Promise.resolve().then(run).catch((error: unknown) => {
      console.warn("[fracture] service setup action failed", error);
      toast.error("Не удалось выполнить действие службы.");
    });
  };
  const status = macosDaemon?.status;
  let action: ServiceAction | null = null;
  if (isMac && status === "requires_approval" && !openedSystemSettings) {
    action = {
      description: "Разрешите Fracture работать в фоне в настройках macOS.",
      label: "Открыть системные настройки",
      run: () => openSettings(openMacosLoginItems),
    };
  } else if (isMac && shouldShowMacosServiceUpgradeBanner(macosServiceFreshness)) {
    action = {
      description: "Fracture перезапустит службу и восстановит активное подключение.",
      label: "Обновить службу",
      run: upgradeMacosService,
    };
  } else if (!ready) {
    if (isMac && (status === "not_registered" || status === "not_found")) {
      action = {
        description: "Fracture установит фоновую службу. macOS может запросить пароль администратора.",
        label: "Установить службу",
        run: installUnsignedMacosDaemon,
      };
    } else if (isWin && !openedSystemSettings) {
      action = {
        description: "Найдите и запустите Fracture Service в списке служб Windows.",
        label: "Открыть службы Windows",
        run: () => openSettings(openWindowsServices),
      };
    } else {
      action = {
        description: status === "requires_approval"
          ? "После разрешения в системных настройках проверьте, запустилась ли служба."
          : "Если служба Fracture уже запущена, проверьте подключение к ней.",
        label: "Проверить службу",
        run: retryBootstrap,
      };
    }
  }

  return (
    <div className="space-y-3">
      <NeoPanel className="space-y-3 p-4 md:p-5">
        <p className="text-on-surface-variant">
          {action?.description ?? "Фоновая служба работает. Можно продолжить настройку."}
        </p>
        {action ? (
          <NeoButton disabled={busy} onClick={() => execute(action.run)}>
            {action.label}
          </NeoButton>
        ) : null}
      </NeoPanel>

      <details className="rounded-md border border-outline-variant/50 px-3 text-sm text-on-surface-variant">
        <summary className="min-h-11 cursor-pointer content-center text-on-surface neo-focus-ring">
          Сведения и диагностика
        </summary>
        <div className="space-y-2 pb-3">
          {error ? <p className="break-words text-error">{error}</p> : null}
          {isMac && macosDaemon ? <p>{macosDaemon.message}</p> : null}
          {!isMac && !isWin ? <p>Служба устанавливается вместе с DEB или RPM.</p> : null}
          <div className="flex flex-wrap gap-2">
            <NeoButton variant="secondary" disabled={busy} onClick={() => execute(openLogs)}>
              Открыть логи
            </NeoButton>
            {isMac && status === "not_registered" ? (
              <NeoButton variant="secondary" disabled={busy} onClick={() => execute(registerMacosDaemon)}>
                Зарегистрировать подписанную службу
              </NeoButton>
            ) : null}
            {isMac && status === "enabled" ? (
              <NeoButton variant="secondary" disabled={busy} onClick={() => execute(handleUnregisterMacosDaemon)}>
                Снять регистрацию
              </NeoButton>
            ) : null}
            {isMac && status === "requires_approval" && openedSystemSettings ? (
              <NeoButton variant="secondary" disabled={busy} onClick={() => execute(openMacosLoginItems)}>
                Системные настройки
              </NeoButton>
            ) : null}
            {isWin && openedSystemSettings ? (
              <NeoButton variant="secondary" disabled={busy} onClick={() => execute(openWindowsServices)}>
                Службы Windows
              </NeoButton>
            ) : null}
          </div>
        </div>
      </details>
    </div>
  );
}
