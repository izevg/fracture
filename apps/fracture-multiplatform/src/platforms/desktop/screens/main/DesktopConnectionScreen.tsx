import { ArrowRight, ListFilter } from "lucide-react";

import { NeoButton, NeoMetricTile, NeoPanel, NeoScreenFrame } from "@/design-system/neo";
import { CONNECTION_MODE_UNSUPPORTED, HeroConnectionCard, TransportPathSelector } from "@/features/connection";
import { getValidatedSelectedProfile, securityLabel, transportLabel } from "@/features/profile";
import { ContextEmptyPanel } from "@/features/settings";
import { useMetricsStream, useTransportPaths } from "@/features/telemetry";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { isTelemetryActive } from "@/shared/connection/phase";
import { noSupportedProfilesContent } from "@/shared/copy/emptyStates";
import { formatBitrateParts, formatPingValue, formatTotalTraffic } from "@/shared/format/metric";

type Props = Pick<DesktopAppState,
  | "snapshot" | "displayError" | "isRecovering" | "bootstrapError" | "busy"
  | "connectionPhase" | "connectionBusy" | "connectionPolicy" | "handleConnectionToggle"
  | "navigateToSetupWizard" | "capabilities" | "selectedProfileTag"
  | "hasInstalledSubscription" | "setActiveScreen" | "connectionMode" | "modeNotice"
  | "modeSwitching" | "pendingConnectionMode" | "preferredPathId" | "selectTransportPath"
  | "baselineBypass" | "baselineWhitelist"
> & { shellHeading?: boolean };

export function DesktopConnectionScreen({
  snapshot, displayError, isRecovering, bootstrapError, busy, connectionPhase,
  connectionBusy, connectionPolicy, handleConnectionToggle, navigateToSetupWizard,
  capabilities, selectedProfileTag, hasInstalledSubscription, setActiveScreen,
  connectionMode, modeNotice, modeSwitching, pendingConnectionMode, preferredPathId, selectTransportPath,
  baselineBypass, baselineWhitelist, shellHeading,
}: Props) {
  const profile = getValidatedSelectedProfile(capabilities, selectedProfileTag);
  const active = isTelemetryActive(connectionPhase);
  const metrics = useMetricsStream({
    platform: "desktop",
    connected: active,
    sessionKey: `${selectedProfileTag ?? ""}|${snapshot?.mode ?? connectionMode}`,
  });
  const paths = useTransportPaths({
    platform: "desktop",
    allowRelayFallback: connectionMode === "proxy",
    enabled: profile !== null && hasInstalledSubscription,
    refreshKey: `${connectionPhase}|${selectedProfileTag ?? ""}|${connectionMode}`,
  });
  const sample = metrics.snapshot;
  const ping = sample?.ping_ms;
  const download = formatBitrateParts(sample?.rx_bps);
  const upload = formatBitrateParts(sample?.tx_bps);
  const traffic = formatTotalTraffic(sample ? sample.rx_bytes_total + sample.tx_bytes_total : null);
  const effectivePaths = paths.snapshot?.paths ?? [];
  const selectedPath = (connectionBusy ? preferredPathId : paths.snapshot?.active_path_id)
    ?? preferredPathId ?? paths.snapshot?.active_path_id ?? null;
  const bypassCount = baselineBypass.filter((entry) => entry.enabled).length;
  const proxyCount = baselineWhitelist.filter((entry) => entry.enabled).length;
  const openServers = () => setActiveScreen("subscriptions");
  const noProfiles = noSupportedProfilesContent(capabilities);

  return (
    <NeoScreenFrame data-screen="desktop-connection" title={shellHeading ? undefined : "Подключение"}>
      {displayError && <p role="alert" className="rounded-lg border border-error/40 bg-error-container/15 p-3 text-sm text-error">{displayError}</p>}
      {isRecovering && <p role="status" className="text-sm text-tertiary-fixed">Восстанавливаем подключение…</p>}
      {modeNotice && <p role="status" className="text-sm text-on-surface-variant">{CONNECTION_MODE_UNSUPPORTED[modeNotice.mode]}</p>}
      {bootstrapError && <NeoButton className="self-start" variant="secondary" onClick={navigateToSetupWizard}>Мастер настройки</NeoButton>}
      {!hasInstalledSubscription && (
        <ContextEmptyPanel title="Подписка не установлена" description="Добавьте подписку и выберите сервер."
          primaryAction={{ label: "Добавить подписку", onClick: openServers }} />
      )}
      {hasInstalledSubscription && !profile && (
        <ContextEmptyPanel title={noProfiles.title} description={noProfiles.description}
          primaryAction={{ label: "Открыть серверы", onClick: openServers }} />
      )}
      <div className="grid min-w-0 items-start gap-4 @container">
        <div className="grid items-start gap-4 @min-[780px]:grid-cols-[minmax(0,1.7fr)_minmax(0,1fr)]">
          <div className="grid min-w-0 gap-4">
            <HeroConnectionCard
              variant="desktop" phase={connectionPhase}
              serverTitle={profile?.display_name ?? "Сервер не выбран"}
              protocolLine={profile ? [profile.protocol.toUpperCase(), transportLabel(profile.transport), securityLabel(profile.security), ping == null ? null : `${ping} мс`].filter(Boolean).join(" · ") : null}
              connectedSinceMs={sample?.connected_since}
              socksPort={snapshot?.engine.listening ? snapshot.engine.port : null}
              httpPort={snapshot?.engine.listening ? snapshot.engine.port : null}
              xrayVersion={snapshot?.engine.xray_version}
              busy={connectionPolicy.disabled || busy || modeSwitching || pendingConnectionMode !== null || (connectionPolicy.intent === "start" && Boolean(modeNotice))}
              onConnect={handleConnectionToggle}
              onDisconnect={handleConnectionToggle}
              onChangeServer={openServers}
            />
            {profile && (
              <TransportPathSelector
                variant="desktop" paths={effectivePaths} selectedPathId={selectedPath}
                onSelect={(id) => {
                  const path = effectivePaths.find((candidate) => candidate.id === id);
                  if (path) void selectTransportPath(path);
                }}
                onCompare={() => void paths.compare()} comparing={paths.comparing}
                compareDisabled={busy || connectionBusy || modeSwitching}
                disabled={busy || connectionBusy || connectionPolicy.disabled || modeSwitching || pendingConnectionMode !== null || Boolean(modeNotice)}
              />
            )}
            {paths.error && <p role="status" className="text-sm text-error">Не удалось получить данные о путях подключения.</p>}
          </div>
          <div className="grid min-w-0 gap-4">
            <NeoPanel className="space-y-3 p-4">
              <h2 className="font-display text-lg text-on-surface">Телеметрия сессии</h2>
              <div className="grid grid-cols-2 gap-2">
                <NeoMetricTile label="Загрузка" value={download.value} unit={download.unit} freshness={metrics.freshness} />
                <NeoMetricTile label="Отдача" value={upload.value} unit={upload.unit} variant="cyan" freshness={metrics.freshness} />
                <NeoMetricTile label="Задержка" value={formatPingValue(ping)} unit="мс" variant="cyan" freshness={metrics.freshness} />
                <NeoMetricTile label="Трафик" value={traffic} freshness={metrics.freshness} />
              </div>
            </NeoPanel>
            <NeoPanel className="p-4">
              <div className="flex flex-wrap items-center justify-between gap-x-2">
                <h2 className="flex items-center gap-2 font-display text-lg"><ListFilter aria-hidden className="size-4 text-primary-fixed" />Активные правила</h2>
                <NeoButton variant="ghost" className="text-tertiary-fixed" onClick={() => setActiveScreen("routing")}>Настроить <ArrowRight aria-hidden className="size-4" /></NeoButton>
              </div>
              <p className="text-sm text-on-surface-variant">{bypassCount > 0 ? "Весь трафик с исключениями" : "Весь трафик"}</p>
              <p className="mt-1 text-sm text-on-surface-variant">Обход напрямую · {bypassCount} / Проксировать · {proxyCount}</p>
            </NeoPanel>
          </div>
        </div>
      </div>
    </NeoScreenFrame>
  );
}
