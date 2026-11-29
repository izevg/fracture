import { useLayoutEffect, useRef } from "react";
import {
  BatteryCharging,
  ChevronRight,
  Terminal,
} from "lucide-react";

import { NeoBadge, NeoButton, NeoMetricTile, NeoPanel } from "@/design-system/neo";
import { NeoTelemetryCharts, NeoTerminal } from "@/features/telemetry";
import { UpdatePanel, useDesktopUpdateNotice } from "@/features/settings";
import { FeatureGateRow } from "@/features/profile";
import {
  vpnPhaseBadgeLabel,
  xrayIntegrationLabel,
  type UseMobileAppReturn,
} from "@/platforms/mobile/useMobileApp";
import { useLogStream } from "@/features/telemetry";
import { useMetricsStream } from "@/features/telemetry";
import { isTelemetryActive } from "@/shared/connection/phase";
import { MOBILE_LOGS_ID, consumeNavScroll } from "@/features/navigation";
import { actionableUnavailableCopy } from "@/shared/copy/emptyStates";
import { formatBitrateValue, formatPingValue, logsEmptyHint } from "@/shared/format/metric";
import {
  featureAvailability,
  getTuningPresetStates,
  supportedProfiles,
} from "@/features/profile";
import { cn } from "@/shared/ui/utils";

interface MobileAdvancedScreenProps {
  app: UseMobileAppReturn;
}

/** Static reference card — no NeoPanel hover/press affordances. */
function TransportPresetCard({
  label,
  description,
  available,
  risky,
  reason,
  nextAction,
}: {
  label: string;
  description: string;
  available: boolean;
  risky?: boolean;
  reason?: string;
  nextAction?: string;
}) {
  return (
    <div
      className={cn(
        "pointer-events-none select-none flex flex-col items-start gap-2 rounded-xl border p-4 text-left",
        available
          ? "border-outline-variant/20 bg-surface-container-low/50"
          : "border-outline-variant/15 bg-surface-container-low/40 opacity-80",
      )}
      aria-disabled={!available || undefined}
    >
      <span
        className={cn(
          "font-body-md text-body-md font-semibold",
          available ? "text-primary" : "text-on-surface-variant",
        )}
      >
        {label}
      </span>
      <span className="font-code-sm text-code-sm text-on-surface-variant">
        {description}
      </span>
      {!available && reason ? (
        <p className="text-sm text-on-surface-variant">{reason}</p>
      ) : null}
      {!available && nextAction ? (
        <p className="text-xs text-on-surface-variant">
          <span className="font-label-caps text-label-caps uppercase tracking-widest text-outline">
            Действие:{" "}
          </span>
          {nextAction}
        </p>
      ) : null}
      {available ? (
        risky ? (
          <NeoBadge variant="meta">Экспериментально</NeoBadge>
        ) : (
          <NeoBadge variant="success">Доступно</NeoBadge>
        )
      ) : (
        <NeoBadge variant="meta">Недоступно</NeoBadge>
      )}
    </div>
  );
}

export function MobileAdvancedScreen({ app }: MobileAdvancedScreenProps) {
  const updateNotice = useDesktopUpdateNotice();
  const {
    runtime,
    preview,
    effectiveCapabilities,
    capabilities,
    hasStoredSubscription,
    openingSettings,
    handleOpenAndroidSettings,
    navigateTo,
    setupIncomplete,
    vpnConnected,
    connectionPhase,
  } = app;

  const logsRef = useRef<HTMLDivElement>(null);
  const logStream = useLogStream({ platform: "mobile", enabled: true });

  useLayoutEffect(() => {
    consumeNavScroll(MOBILE_LOGS_ID, logsRef.current);
  }, []);
  const metrics = useMetricsStream({ platform: "mobile", connected: isTelemetryActive(connectionPhase) });
  const logEmptyMessage = logsEmptyHint({
    connected: vpnConnected,
    hasLogError: Boolean(logStream.error),
    hasEvents: logStream.events.length > 0,
  });

  const effectiveCapabilitiesResolved =
    effectiveCapabilities ?? preview?.capabilities ?? null;
  const tuningPresets = getTuningPresetStates(effectiveCapabilitiesResolved);
  const tunPerAppGate = featureAvailability(effectiveCapabilitiesResolved, "tun_per_app");
  const killSwitchGate = featureAvailability(effectiveCapabilitiesResolved, "kill_switch");
  const profileCapabilities = capabilities ?? effectiveCapabilitiesResolved;
  const supportedProfileCount = supportedProfiles(profileCapabilities).length;
  const canSwitchProfiles = hasStoredSubscription && supportedProfileCount > 1;

  const transportHelpCopy = !hasStoredSubscription
    ? "На телефоне пресеты транспорта только для просмотра. Сначала установите подписку."
    : supportedProfileCount <= 1
      ? "На телефоне пресеты транспорта только для просмотра. В подписке один профиль — переключить транспорт нельзя."
      : "На телефоне пресеты транспорта только для просмотра. Чтобы сменить транспорт, выберите другой профиль подписки на экране Подключение.";

  return (
    <div className="flex w-full flex-col gap-6">
      <header>
        <h1
          tabIndex={-1}
          data-screen-heading=""
          className="neo-focus-ring font-display text-headline-lg-mobile text-primary md:text-headline-lg"
        >
          Расширенные параметры
        </h1>
        <p className="mt-2 font-body-md text-body-md text-on-surface-variant">
          Диагностика и системные настройки Android
        </p>
        <p className="mt-2 text-sm text-on-surface-variant/90">
          Транспорт здесь справочный. Основные действия — на экране Подключение.
        </p>
        <UpdatePanel automaticOffer={updateNotice} isAndroid />
      </header>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-12">
        <div className="flex flex-col gap-6 lg:col-span-8">
          <NeoPanel elevated className="min-w-0 p-5 md:p-6">
            <div className="mb-4 flex flex-wrap items-center justify-between gap-2">
              <h2 className="font-label-caps text-label-caps uppercase text-primary-fixed">
                Настройки транспорта
              </h2>
              <NeoBadge variant="meta">Только просмотр</NeoBadge>
            </div>
            <p className="mb-4 text-sm text-on-surface-variant">{transportHelpCopy}</p>
            {canSwitchProfiles ? (
              <NeoButton
                variant="ghost"
                size="sm"
                className="mb-4 px-0"
                onClick={() => navigateTo("connection")}
              >
                Выбрать профиль на экране Подключение
              </NeoButton>
            ) : null}
            {!hasStoredSubscription ? (
              <NeoButton
                variant="ghost"
                size="sm"
                className="mb-4 px-0"
                onClick={() => navigateTo("connection")}
              >
                Перейти к подключению
              </NeoButton>
            ) : null}
            <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
              {tuningPresets.map((preset) => {
                if (preset.available) {
                  return (
                    <TransportPresetCard
                      key={preset.value}
                      label={preset.label}
                      description={preset.description}
                      available
                      risky={preset.risky}
                    />
                  );
                }

                const { reason, nextAction } = actionableUnavailableCopy(
                  preset.reason,
                  preset.nextAction,
                );

                return (
                  <TransportPresetCard
                    key={preset.value}
                    label={preset.label}
                    description={preset.description}
                    available={false}
                    reason={reason}
                    nextAction={nextAction ?? undefined}
                  />
                );
              })}
            </div>
          </NeoPanel>

          <NeoPanel elevated className="p-5 md:p-6">
            <h2 className="mb-4 font-label-caps text-label-caps uppercase text-primary-fixed">
              Возможности платформы
            </h2>
            <div className="flex flex-col gap-3">
              {tunPerAppGate ? (
                <FeatureGateRow availability={tunPerAppGate} />
              ) : (
                <NeoPanel className="border-outline-variant/20 bg-surface-container-low/50 p-3 opacity-80">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-label-caps text-label-caps text-on-surface">
                      Per-app VPN
                    </span>
                    <NeoBadge variant="default">Не поддерживается</NeoBadge>
                  </div>
                  <p className="mt-1 text-sm text-on-surface-variant">
                    Установите подписку, чтобы увидеть доступность per-app маршрутизации.
                  </p>
                </NeoPanel>
              )}
              {killSwitchGate ? (
                <FeatureGateRow availability={killSwitchGate} />
              ) : (
                <NeoPanel className="border-outline-variant/20 bg-surface-container-low/50 p-3 opacity-80">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-label-caps text-label-caps text-on-surface">
                      Kill switch
                    </span>
                    <NeoBadge variant="default">Не поддерживается</NeoBadge>
                  </div>
                  <p className="mt-1 text-sm text-on-surface-variant">
                    Установите подписку, чтобы увидеть доступность аварийного отключения.
                  </p>
                </NeoPanel>
              )}
            </div>
          </NeoPanel>

          {runtime && (
            <NeoPanel className="p-5">
              <h2 className="mb-3 font-label-caps text-label-caps uppercase text-on-surface-variant">
                Состояние приложения
              </h2>
              <dl className="grid gap-2 text-sm">
                <div className="flex justify-between gap-2">
                  <dt className="text-on-surface-variant">Платформа</dt>
                  <dd className="font-code-sm text-code-sm">{runtime.platform}</dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-on-surface-variant">Xray</dt>
                  <dd className="font-code-sm text-code-sm">
                    {xrayIntegrationLabel(runtime.xray_integration)}
                  </dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-on-surface-variant">VPN</dt>
                  <dd>
                    <NeoBadge variant="meta">
                      {vpnPhaseBadgeLabel(runtime.vpn_phase)}
                    </NeoBadge>
                  </dd>
                </div>
                {preview && (
                  <div className="flex justify-between gap-2">
                    <dt className="text-on-surface-variant">Профилей в предпросмотре</dt>
                    <dd className="font-code-sm text-code-sm text-primary-fixed">
                      {preview.profile_count}
                    </dd>
                  </div>
                )}
              </dl>
            </NeoPanel>
          )}
        </div>

        <div className="flex flex-col gap-6 lg:col-span-4">
          <NeoPanel elevated className="p-5">
            <h2 className="mb-3 font-label-caps text-label-caps uppercase text-primary-fixed">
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

          <div id={MOBILE_LOGS_ID} ref={logsRef}>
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

          <NeoPanel elevated className="p-5">
            <h2 className="mb-4 font-label-caps text-label-caps uppercase text-primary-fixed">
              Утилиты
            </h2>
            <div className="flex flex-col gap-4">
              <button
                type="button"
                className="neo-focus-ring neo-interactive-press group flex w-full items-center justify-between rounded-lg bg-surface-container-low p-3 text-left transition-colors hover:bg-surface-container"
                disabled={openingSettings === "battery_optimization_request"}
                data-focus-key="android-battery"
                onClick={() =>
                  void handleOpenAndroidSettings("battery_optimization_request")
                }
              >
                <div className="flex items-center gap-3">
                  <BatteryCharging className="size-5 text-secondary-fixed" />
                  <span className="font-body-md text-body-md text-primary">
                    Игнорировать оптимизацию
                  </span>
                </div>
                <ChevronRight className="size-5 text-on-surface-variant transition-colors group-hover:text-primary-fixed" />
              </button>

              <NeoButton
                variant="ghost"
                className="w-full justify-between"
                disabled={openingSettings === "app_details"}
                data-focus-key="android-app-details"
                onClick={() => void handleOpenAndroidSettings("app_details")}
              >
                <span className="flex items-center gap-3">
                  <Terminal className="size-4 text-tertiary-fixed" />
                  Настройки приложения
                </span>
                <ChevronRight className="size-4" />
              </NeoButton>

              {setupIncomplete && (
                <NeoButton
                  variant="secondary"
                  className="w-full"
                  onClick={() => navigateTo("setup-wizard")}
                >
                  Мастер настройки
                </NeoButton>
              )}
            </div>
          </NeoPanel>
        </div>
      </div>
    </div>
  );
}
