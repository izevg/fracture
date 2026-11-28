import { TunnelSettingsPanel } from "@/features/connection";
import { TransportTuningPanel, UpdatePanel, VersionRow } from "@/features/settings";
import { NeoButton, NeoMetricTile, NeoPanel, NeoScreenFrame } from "@/design-system/neo";
import { NeoTelemetryCharts, NeoTerminal } from "@/features/telemetry";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { useLogStream } from "@/features/telemetry";
import { useMetricsStream } from "@/features/telemetry";
import { isTelemetryActive } from "@/shared/connection/phase";
import { formatBitrateValue, formatPingValue, logsEmptyHint } from "@/shared/format/metric";
import { hasTunnelSettingsErrors } from "@/shared/validation/validation";
import { getTuningPresetStates } from "@/features/profile";
import type { DesktopUpdate } from "@/types";

type Props = Pick<
  DesktopAppState,
  | "tuningDraft"
  | "setTuningDraft"
  | "tunnelDraft"
  | "setTunnelDraft"
  | "tunnelErrors"
  | "handleSaveTunnel"
  | "busy"
  | "baselineConfig"
  | "snapshot"
  | "handleSaveTuning"
  | "openLogs"
  | "isConnected"
  | "connectionPhase"
  | "appBuild"
  | "macosServiceFreshness"
> & { automaticUpdate?: Extract<DesktopUpdate, { status: "available" }> | null };

export function DesktopAdvancedScreen({
  tuningDraft,
  setTuningDraft,
  tunnelDraft,
  setTunnelDraft,
  tunnelErrors,
  handleSaveTunnel,
  busy,
  baselineConfig,
  snapshot,
  handleSaveTuning,
  openLogs,
  isConnected,
  connectionPhase,
  appBuild,
  macosServiceFreshness,
  automaticUpdate = null,
}: Props) {
  const logStream = useLogStream({ platform: "desktop", enabled: true });
  const metrics = useMetricsStream({ platform: "desktop", connected: isTelemetryActive(connectionPhase) });
  const logEmptyMessage = logsEmptyHint({
    connected: isConnected,
    hasLogError: Boolean(logStream.error),
    hasEvents: logStream.events.length > 0,
  });
  const tuningCapabilities =
    baselineConfig?.subscription_metadata?.capabilities ?? null;
  const selectedTuningPreset = getTuningPresetStates(tuningCapabilities).find(
    (preset) => preset.value === tuningDraft.profile,
  );
  const tuningSaveDisabled =
    busy || Boolean(selectedTuningPreset && !selectedTuningPreset.available);

  return (
    <NeoScreenFrame title="Расширенные настройки">
      <p className="mb-2 font-body-md text-body-md text-on-surface-variant">
        Транспорт и диагностика — для опытных пользователей. Основные действия на экране
        Подключение.
      </p>
      <div className="flex w-full flex-col gap-grid-gutter lg:grid lg:grid-cols-12 lg:gap-grid-gutter">
        <div className="flex flex-col gap-grid-gutter lg:col-span-8">
        <NeoPanel elevated className="overflow-visible p-4 md:p-6">
          <TransportTuningPanel
            tuning={tuningDraft}
            onChange={setTuningDraft}
            busy={busy}
            hasSubscription={Boolean(baselineConfig?.subscription_source)}
            capabilities={baselineConfig?.subscription_metadata?.capabilities ?? null}
          />
        </NeoPanel>

        <div className="flex flex-wrap gap-2">
          <NeoButton disabled={tuningSaveDisabled} onClick={() => void handleSaveTuning()}>
            Сохранить транспортную настройку
          </NeoButton>
        </div>

        <NeoPanel className="p-4 md:p-6">
          <h2 className="mb-1 font-display text-headline-lg-mobile text-on-surface">
            Настройки туннеля
          </h2>
          <p className="mb-4 text-sm text-on-surface-variant">
            Применяются в режиме «Туннель». Изменения вступают в силу при следующем подключении.
          </p>
          <TunnelSettingsPanel
            value={tunnelDraft}
            errors={tunnelErrors}
            onChange={setTunnelDraft}
            disabled={busy}
          />
          <NeoButton
            className="mt-4"
            disabled={busy || hasTunnelSettingsErrors(tunnelErrors)}
            onClick={() => void handleSaveTunnel()}
          >
            Сохранить настройки туннеля
          </NeoButton>
        </NeoPanel>

        <NeoPanel className="p-4 md:p-6">
          <h2 className="mb-4 font-display text-headline-lg-mobile text-on-surface">
            Пути и логи
          </h2>
          <dl className="space-y-3 font-code-sm text-code-sm">
            <VersionRow
              appBuild={appBuild ?? macosServiceFreshness?.app_build ?? null}
              serviceBuild={
                macosServiceFreshness?.service_build ?? snapshot?.service.build ?? null
              }
            />
            <div>
              <dt className="text-on-surface-variant">Конфиг Xray</dt>
              <dd>
                <code className="text-xs text-on-surface">
                  {baselineConfig?.xray_config_path ?? "—"}
                </code>
              </dd>
            </div>
            <div>
              <dt className="text-on-surface-variant">Бинарник Xray</dt>
              <dd>
                <code className="text-xs text-on-surface">
                  {snapshot?.engine.xray_bin ?? "—"}
                </code>
              </dd>
            </div>
          </dl>
          <NeoButton
            variant="secondary"
            disabled={busy}
            className="mt-4"
            onClick={() => void openLogs().catch(() => undefined)}
          >
            Открыть папку логов
          </NeoButton>
        </NeoPanel>
        <UpdatePanel automaticOffer={automaticUpdate} />
        </div>

        <div className="flex flex-col gap-grid-gutter lg:col-span-4">
          <NeoPanel className="p-4">
            <h2 className="mb-3 font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant">
              Телеметрия
            </h2>
            <div className="grid grid-cols-3 gap-2">
              <NeoMetricTile
                label="PING"
                value={formatPingValue(metrics.snapshot?.ping_ms)}
                unit="мс"
                freshness={metrics.freshness}
              />
              <NeoMetricTile
                label="RX"
                value={formatBitrateValue(metrics.snapshot?.rx_bps)}
                unit="Mbps"
                variant="cyan"
                freshness={metrics.freshness}
              />
              <NeoMetricTile
                label="TX"
                value={formatBitrateValue(metrics.snapshot?.tx_bps)}
                unit="Mbps"
                variant="secondary"
                freshness={metrics.freshness}
              />
            </div>
            <NeoTelemetryCharts
              className="mt-4"
              history={metrics.history}
              freshness={metrics.freshness}
            />
          </NeoPanel>

          <NeoTerminal
            className="h-96"
            header="XRAY_LOG_STREAM"
            events={logStream.events}
            toolbar="full"
            autoScroll
            autoScrollLocked={logStream.autoScrollLocked}
            onAutoScrollLockedChange={logStream.setAutoScrollLocked}
            onCopySanitized={() => logStream.copySanitizedLines()}
            showCursor
            cursorPulse
            animateLines
            emptyMessage={logEmptyMessage}
          />
        </div>
      </div>
    </NeoScreenFrame>
  );
}
