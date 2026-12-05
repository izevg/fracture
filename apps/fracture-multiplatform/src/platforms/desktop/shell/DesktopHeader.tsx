import { useId } from "react";
import { Description as DialogDescription } from "@radix-ui/react-dialog";
import { ArrowUpCircle, Shield, ShieldCheck } from "lucide-react";

import { NeoButton, NeoSwitch } from "@/design-system/neo";
import { CONNECTION_MODE_UNSUPPORTED, isModeSupported } from "@/features/connection";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { shouldShowMacosServiceUpgradeBanner } from "@/shared/platform/macosServiceUpgrade";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/surface/dialog";
import { cn } from "@/shared/ui/utils";
import type { ConnectionMode } from "@/types";

type Props = Pick<DesktopAppState,
  | "activeScreen" | "setActiveScreen" | "connectionMode" | "requestConnectionMode" | "supportedModes"
  | "modeSwitching" | "pendingConnectionMode" | "confirmConnectionMode" | "cancelConnectionMode"
  | "snapshot" | "busy" | "connectionBusy" | "isMac" | "macosServiceFreshness" | "onboardingReadiness"
> & { updateVersion?: string; onOpenUpdate: () => void };

const modes: ReadonlyArray<{ mode: ConnectionMode; label: string }> = [
  { mode: "proxy", label: "Прокси" }, { mode: "tunnel", label: "TUN" },
];

export function DesktopHeader(app: Props) {
  const modeGroup = useId();
  const serviceVersion = app.snapshot?.service.build?.version ?? app.macosServiceFreshness?.service_build?.version;
  const serviceStale = app.isMac && shouldShowMacosServiceUpgradeBanner(app.macosServiceFreshness);
  const ready = !serviceStale && app.onboardingReadiness.permissions_ready;
  const modeLocked = app.busy || app.connectionBusy || app.modeSwitching || app.pendingConnectionMode !== null;

  return (
    <header className="z-30 flex min-h-16 shrink-0 flex-wrap items-center justify-between gap-2 border-b border-outline-variant/35 bg-surface px-4 py-2">
      {app.activeScreen === "connection" && <h1 className="font-display text-headline-lg-mobile" data-screen-heading="" tabIndex={-1}>Подключение</h1>}
      <div className="ml-auto flex flex-wrap items-center justify-end gap-2">
        {app.updateVersion && (
          <NeoButton variant="secondary" className="border-primary-fixed/40 text-primary-fixed"
            onClick={app.onOpenUpdate}><ArrowUpCircle aria-hidden className="size-4" /> Доступно v{app.updateVersion.replace(/^v/i, "")}</NeoButton>
        )}
        <div role="radiogroup" aria-label="Режим подключения" className="inline-flex rounded-lg border border-outline-variant/40 bg-surface-container-low p-0.5">
          {modes.map(({ mode, label }) => {
            const supported = isModeSupported(app.supportedModes, mode);
            return (
              <label key={mode} title={!supported ? CONNECTION_MODE_UNSUPPORTED[mode] : undefined}
                className={cn("flex min-h-11 items-center rounded-md px-3 text-sm has-focus-visible:outline-2 has-focus-visible:outline-primary-fixed",
                  app.connectionMode === mode ? "bg-secondary-container text-on-secondary-container" : "text-on-surface-variant",
                  supported && !modeLocked ? "cursor-pointer" : "opacity-60")}>
                <input type="radio" className="sr-only" name={modeGroup} checked={app.connectionMode === mode}
                  disabled={modeLocked || !supported} onChange={() => void app.requestConnectionMode(mode)} />
                {label}
              </label>
            );
          })}
        </div>
        <span className="flex min-h-11 items-center gap-2 rounded-lg border border-outline-variant/35 px-3 text-xs text-on-surface-variant"
          title="Kill Switch недоступен в текущей версии службы">
          <Shield aria-hidden className="size-4" /> Kill Switch
          <NeoSwitch size="sm" checked={false} disabled aria-label="Kill Switch · недоступен" />
        </span>
        <NeoButton variant="secondary" className={ready ? "text-primary-fixed" : "text-tertiary-fixed"}
          onClick={() => app.setActiveScreen(ready ? "permissions" : "service-setup")}>
          <ShieldCheck aria-hidden className="size-4" /> Сервис{serviceVersion ? ` v${serviceVersion}` : ""} · {serviceStale ? "Обновить" : ready ? "OK" : "Проверить"}
        </NeoButton>
      </div>

      <Dialog open={app.pendingConnectionMode !== null} onOpenChange={(open) => { if (!open) app.cancelConnectionMode(); }}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{app.pendingConnectionMode === "tunnel" ? "Переподключиться в режиме TUN?" : "Переподключиться в режиме прокси?"}</DialogTitle>
            <DialogDescription>Текущее подключение будет перезапущено.</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <NeoButton variant="secondary" onClick={app.cancelConnectionMode}>Отмена</NeoButton>
            <NeoButton onClick={() => void app.confirmConnectionMode()}>Переподключить</NeoButton>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </header>
  );
}
