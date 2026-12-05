import { ExternalLink, Shield, Terminal } from "lucide-react";
import { toast } from "sonner";

import { NeoBadge, NeoButton, NeoPanel, NeoScreenFrame } from "@/design-system/neo";
import { isModeSupported, TunnelSettingsPanel } from "@/features/connection";
import { BypassAdaptersSection } from "@/features/settings";
import { NeoTerminal, useLogStream, useMetricsStream, useTransportPaths } from "@/features/telemetry";
import { DesktopUpdateControls } from "@/platforms/desktop/screens/maintenance/DesktopUpdateControls";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { isTelemetryActive } from "@/shared/connection/phase";
import { logsEmptyHint } from "@/shared/format/metric";
import { hasTunnelSettingsErrors } from "@/shared/validation/validation";
import type { DesktopUpdate } from "@/types";

type Props = Pick<DesktopAppState,
  | "appBuild" | "busy" | "connectionBusy" | "connectionPhase" | "connectionMode" | "modeSwitching"
  | "pendingConnectionMode" | "requestConnectionMode" | "supportedModes" | "snapshot" | "selectedProfileTag"
  | "setActiveScreen" | "isMac" | "isWin" | "openMacosLoginItems" | "openWindowsServices"
  | "openLogs" | "tunnelDraft" | "setTunnelDraft" | "tunnelErrors" | "handleSaveTunnel"
> & {
  automaticUpdate?: Extract<DesktopUpdate, { status: "available" }> | null;
  onOpenUpdate?: (offer: Extract<DesktopUpdate, { status: "available" }>) => void;
};

export function DesktopAdvancedScreen({ automaticUpdate, onOpenUpdate, ...app }: Props) {
  const logs = useLogStream({ platform: "desktop" });
  const connected = isTelemetryActive(app.connectionPhase);
  const metrics = useMetricsStream({
    platform: "desktop", connected,
    sessionKey: `${app.selectedProfileTag ?? ""}|${app.snapshot?.mode ?? app.connectionMode}`,
  });
  const paths = useTransportPaths({
    platform: "desktop", enabled: Boolean(app.selectedProfileTag), allowRelayFallback: app.connectionMode === "proxy",
    refreshKey: `${app.selectedProfileTag}|${app.connectionMode}`,
  });
  const webRtcReady = Boolean(paths.snapshot?.paths.some((path) => path.kind === "telemost_sfu"
    && (path.availability === "ready" || path.availability === "consent_required")));
  const locked = app.busy || app.connectionBusy || app.modeSwitching || app.pendingConnectionMode !== null;

  const run = async (action: () => Promise<void>, message: string) => {
    try {
      await action();
    } catch (error) {
      console.warn("[fracture] desktop settings action failed", error);
      toast.error(message);
    }
  };

  return (
    <NeoScreenFrame data-screen="desktop-settings" title="Настройки и диагностика" mainClassName="@container">
      <div className="grid min-w-0 flex-1 items-stretch gap-4 @min-[520px]:grid-cols-[minmax(0,1fr)_minmax(0,1.3fr)]">
        <div className="grid min-w-0 content-start gap-4">
          <BypassAdaptersSection variant="desktop" webRtcReady={webRtcReady} />
          <NeoPanel className="grid gap-4 p-4">
            <h2 className="font-display text-lg">Система и туннель</h2>
            <div className="flex flex-wrap gap-2" aria-label="Системный режим">
              <NeoButton variant={app.connectionMode === "proxy" ? "primary" : "secondary"} aria-pressed={app.connectionMode === "proxy"}
                disabled={locked || !isModeSupported(app.supportedModes, "proxy")}
                onClick={() => void app.requestConnectionMode("proxy")}>Системный прокси</NeoButton>
              <NeoButton variant={app.connectionMode === "tunnel" ? "primary" : "secondary"} aria-pressed={app.connectionMode === "tunnel"}
                disabled={locked || !isModeSupported(app.supportedModes, "tunnel")}
                onClick={() => void app.requestConnectionMode("tunnel")}>TUN-туннель</NeoButton>
            </div>
            {app.connectionMode === "tunnel" && (
              <details className="border-t border-outline-variant/35">
                <summary className="neo-focus-ring min-h-11 cursor-pointer content-center text-sm">DNS и MTU</summary>
                <TunnelSettingsPanel value={app.tunnelDraft} errors={app.tunnelErrors} onChange={app.setTunnelDraft} disabled={locked} />
                <NeoButton className="mt-3" disabled={locked || hasTunnelSettingsErrors(app.tunnelErrors)}
                  onClick={() => void app.handleSaveTunnel()}>Сохранить настройки туннеля</NeoButton>
              </details>
            )}
            <div className="grid divide-y divide-outline-variant/35">
              <div className="flex flex-wrap items-center justify-between gap-2 py-2">
                <span className="text-sm">Kill Switch (Firewall)</span><NeoBadge>Недоступен</NeoBadge>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2 py-2">
                <span className="text-sm">Автозапуск</span>
                {app.isMac || app.isWin ? (
                  <NeoButton variant="ghost" className="text-tertiary-fixed"
                    onClick={() => void run(app.isMac ? app.openMacosLoginItems : app.openWindowsServices, "Не удалось открыть системные настройки.")}>
                    Системные настройки <ExternalLink aria-hidden className="size-4" />
                  </NeoButton>
                ) : <NeoBadge>Настраивается в ОС</NeoBadge>}
              </div>
            </div>
            <NeoButton variant="secondary" className="justify-self-start" onClick={() => app.setActiveScreen("permissions")}>
              <Shield aria-hidden className="size-4" /> Права и защита
            </NeoButton>
          </NeoPanel>
          <DesktopUpdateControls version={app.appBuild?.version} offer={automaticUpdate}
            onOpenUpdate={onOpenUpdate} onWhatsNew={() => app.setActiveScreen("whats-new")} />
          <NeoPanel className="grid gap-2 p-4">
            <h2 className="font-display text-lg">Диагностика</h2>
            <div className="flex flex-wrap gap-2">
              <NeoButton variant="secondary" onClick={() => void run(app.openLogs, "Не удалось открыть папку логов.")}>
                <Terminal aria-hidden className="size-4" /> Открыть папку логов
              </NeoButton>
              <NeoButton variant="ghost" disabled={!logs.events.length} onClick={() => void run(async () => {
                await logs.copySanitizedLines();
                toast.success("Диагностика скопирована");
              }, "Не удалось скопировать диагностику.")}>Копировать диагностику</NeoButton>
            </div>
          </NeoPanel>
        </div>
        <NeoTerminal
          className="sticky top-0 h-[min(720px,calc(100dvh-150px))] min-h-[360px] min-w-0"
          events={logs.events} header="XRAY_LOG_STREAM" toolbar="full" showLevelPrefix autoScroll
          autoScrollLocked={logs.autoScrollLocked} onAutoScrollLockedChange={logs.setAutoScrollLocked}
          onCopySanitized={logs.copySanitizedLines}
          sessionId={metrics.snapshot?.session_id} sessionStartedAtMs={metrics.snapshot?.connected_since}
          emptyMessage={logsEmptyHint({ connected, hasLogError: Boolean(logs.error), hasEvents: logs.events.length > 0 }) ?? undefined}
        />
      </div>
    </NeoScreenFrame>
  );
}
