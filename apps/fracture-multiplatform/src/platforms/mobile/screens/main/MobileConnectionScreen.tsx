import { AlertTriangle, Info, Link2, ScrollText, Signal, Wrench } from "lucide-react";
import { useState } from "react";

import { RelayFallbackControls } from "@/features/connection";
import { ContextEmptyPanel } from "@/features/settings";
import { NeoBadge, NeoButton, NeoConnectionToggle, NeoMetricTile, NEO_CARD_HOVER_TITLE_CLASS, NeoPanel } from "@/design-system/neo";
import { NeoTerminal } from "@/features/telemetry";
import {
  CapabilityBadge,
  MobileProfileSheet,
  UnsupportedReason,
} from "@/features/profile";
import {
  vpnPhaseBadgeLabel,
  vpnStatusLabel,
  xrayIntegrationLabel,
  type UseMobileAppReturn,
} from "@/platforms/mobile/useMobileApp";
import {
  connectionPhaseLabel,
  isConnectingVisual,
  isTelemetryActive,
} from "@/shared/connection/phase";
import type { NavMode } from "@/features/navigation";
import { useLogStream } from "@/features/telemetry";
import { useMetricsStream } from "@/features/telemetry";
import { MOBILE_LOGS_ID, requestNavScroll } from "@/features/navigation";
import { formatBitrateValue, formatPingValue, logsEmptyHint, metricsEmptyHint } from "@/shared/format/metric";
import {
  noSupportedProfilesContent,
  subscriptionEmptyContent,
} from "@/shared/copy/emptyStates";
import {
  securityLabel,
  supportedProfiles,
  transportLabel,
  unsupportedProfiles,
} from "@/features/profile";
import type { AndroidVpnState } from "@/types";
import { cn } from "@/shared/ui/utils";

const VPN_ERROR_BANNER_STATES: AndroidVpnState[] = [
  "permission_denied",
  "revoked",
  "another_vpn_active",
  "xray_runtime_missing",
];

const VPN_INFO_BANNER_STATES: AndroidVpnState[] = [
  "permission_required",
  "reconnecting",
];

function vpnBannerTitle(state: AndroidVpnState): string {
  switch (state) {
    case "permission_denied":
      return "Разрешение VPN отклонено";
    case "revoked":
      return "Разрешение VPN отозвано";
    case "another_vpn_active":
      return "Активен другой VPN";
    case "xray_runtime_missing":
      return "Xray недоступен";
    case "permission_required":
      return "Требуется разрешение VPN";
    case "reconnecting":
      return "Переподключение VPN";
    default:
      return vpnStatusLabel(state);
  }
}

function vpnBannerFallbackMessage(state: AndroidVpnState): string {
  switch (state) {
    case "permission_denied":
      return "Подтвердите создание VPN-подключения в системном диалоге Android.";
    case "revoked":
      return "Система отозвала VPN-доступ. Подключитесь снова и подтвердите разрешение.";
    case "another_vpn_active":
      return "Отключите другой VPN-профиль в настройках Android и повторите попытку.";
    case "xray_runtime_missing":
      return "Встроенная среда Xray не найдена. Проверьте сборку приложения.";
    case "permission_required":
      return "Нажмите переключатель подключения, чтобы запросить разрешение VPN.";
    case "reconnecting":
      return "Сеть восстанавливается. Туннель переподключится автоматически по сохранённой конфигурации.";
    default:
      return "";
  }
}

interface MobileConnectionScreenProps {
  app: UseMobileAppReturn;
  navMode: NavMode;
}

export function MobileConnectionScreen({ app, navMode }: MobileConnectionScreenProps) {
  const {
    runtime,
    preview,
    installResult,
    vpnStatus,
    vpnConnected,
    setupIncomplete,
    busy,
    connectionPhase,
    connectionPolicy,
    hasStoredSubscription,
    capabilities,
    selectedProfile,
    selectedProfileTag,
    profileSelectionNotice,
    profileGateReason,
    selectProfile,
    handleConnectionToggle,
    relayFallback,
    navigateTo,
  } = app;

  const [profileSheetOpen, setProfileSheetOpen] = useState(false);
  const compactHero = navMode !== "bottom";

  const logStream = useLogStream({ platform: "mobile", enabled: true });
  const telemetryActive = isTelemetryActive(connectionPhase);
  const metrics = useMetricsStream({
    platform: "mobile",
    connected: telemetryActive,
  });

  const toggleLabel = connectionPhaseLabel(connectionPhase);
  const toggleDisabled = connectionPolicy.disabled;
  const activePreview = installResult?.preview ?? preview;
  const hasProfileContext = hasStoredSubscription || Boolean(capabilities);
  const supportedProfileList = supportedProfiles(capabilities);
  const supportedCount =
    capabilities?.supported_profile_count ?? supportedProfileList.length;
  const hasSupportedProfiles = supportedProfileList.length > 0;
  const hasMultipleProfiles = supportedProfileList.length > 1;
  const profileTitle = selectedProfile
    ? selectedProfile.display_name || selectedProfile.tag
    : selectedProfileTag
      ? selectedProfileTag
      : "Профиль не выбран";
  const canChangeProfile =
    hasStoredSubscription && hasSupportedProfiles && hasMultipleProfiles;
  const noSubscriptionContent = subscriptionEmptyContent("no_subscription", "mobile");
  const noSupportedContent = noSupportedProfilesContent(capabilities);
  const unsupportedProfileWarnings = unsupportedProfiles(capabilities).flatMap(
    (profile) => profile.warnings ?? [],
  );
  const skippedErrors = capabilities?.skipped_errors ?? [];
  const metricsHint =
    metrics.freshness !== "live"
      ? metricsEmptyHint(metrics.freshness, telemetryActive, metrics.error)
      : null;
  const logEmptyMessage = logsEmptyHint({
    connected: telemetryActive,
    hasLogError: Boolean(logStream.error),
    hasEvents: logStream.events.length > 0,
  });

  const vpnState = vpnStatus?.state;
  const showErrorBanner =
    vpnState != null && VPN_ERROR_BANNER_STATES.includes(vpnState);
  const showInfoBanner =
    vpnState != null && VPN_INFO_BANNER_STATES.includes(vpnState);
  const bannerMessage =
    vpnStatus?.message ??
    runtime?.message ??
    (vpnState ? vpnBannerFallbackMessage(vpnState) : null);

  const statusMessage = vpnConnected
    ? [
        vpnStatus?.message ?? "VPN-туннель активен",
        selectedProfile
          ? `Профиль: ${selectedProfile.display_name || selectedProfile.tag}`
          : selectedProfileTag
            ? `Профиль: ${selectedProfileTag}`
            : null,
        vpnStatus?.listening ? "Xray прослушивает локальный порт" : null,
      ]
        .filter(Boolean)
        .join(" · ")
    : profileGateReason ??
      vpnStatus?.message ??
      runtime?.message ??
      "VPN не подключён. Установите подписку и подтвердите разрешение Android.";

  return (
    <>
      <section
        className={cn(
          "flex flex-1 flex-col items-center md:max-w-md",
          compactHero
            ? "justify-start gap-3 pt-1"
            : "justify-center gap-8 md:min-h-full",
        )}
      >
        <h1 tabIndex={-1} data-screen-heading="" className="sr-only">
          Подключение
        </h1>
        <NeoConnectionToggle
          phase={connectionPhase}
          connected={connectionPhase === "connected"}
          connecting={isConnectingVisual(connectionPhase)}
          disabled={toggleDisabled}
          label={toggleLabel}
          onToggle={handleConnectionToggle}
          size={compactHero ? "sm" : "md"}
        />

        <RelayFallbackControls {...relayFallback} />

        <div
          className={cn(
            "grid w-full max-w-md grid-cols-3",
            compactHero ? "gap-2" : "gap-3 md:gap-4",
          )}
        >
          <NeoMetricTile
            label="PING"
            value={formatPingValue(metrics.snapshot?.ping_ms)}
            unit="мс"
            freshness={metrics.freshness}
          />
          <NeoMetricTile
            label="RX"
            variant="cyan"
            value={formatBitrateValue(metrics.snapshot?.rx_bps)}
            unit="Mbps"
            freshness={metrics.freshness}
          />
          <NeoMetricTile
            label="TX"
            variant="secondary"
            value={formatBitrateValue(metrics.snapshot?.tx_bps)}
            unit="Mbps"
            freshness={metrics.freshness}
          />
        </div>

        {metricsHint ? (
          <p className="max-w-md text-center text-sm text-on-surface-variant">{metricsHint}</p>
        ) : null}

        {(showErrorBanner || showInfoBanner) && vpnState && (
          <NeoPanel
            className={cn(
              "max-w-md p-4",
              showErrorBanner
                ? "border-error/40 bg-error/10"
                : "border-tertiary-fixed/30 bg-tertiary-container/10",
            )}
          >
            <div className="flex items-start gap-3">
              {showErrorBanner ? (
                <AlertTriangle
                  className="mt-0.5 size-5 shrink-0 text-error"
                  aria-hidden
                />
              ) : (
                <Info
                  className="mt-0.5 size-5 shrink-0 text-tertiary-fixed"
                  aria-hidden
                />
              )}
              <div className="space-y-1">
                <p className="font-body-md text-body-md font-semibold text-on-surface">
                  {vpnBannerTitle(vpnState)}
                </p>
                {bannerMessage ? (
                  <p className="text-sm text-on-surface-variant">{bannerMessage}</p>
                ) : null}
              </div>
            </div>
          </NeoPanel>
        )}

        <p
          className={cn(
            "max-w-sm text-center font-code-sm text-code-sm",
            vpnConnected ? "text-primary-fixed" : "text-on-surface-variant",
          )}
        >
          {statusMessage}
        </p>
      </section>

      <section className="flex w-full flex-col gap-4 md:w-80 lg:w-96">
        {!hasProfileContext ? (
          <ContextEmptyPanel
            compact
            title={noSubscriptionContent.title}
            description={noSubscriptionContent.description}
            primaryAction={{
              label: noSubscriptionContent.primaryCta.label,
              onClick: () => navigateTo("subscriptions"),
            }}
          >
            {runtime ? (
              <NeoBadge variant="default">
                {vpnPhaseBadgeLabel(runtime.vpn_phase)}
              </NeoBadge>
            ) : null}
          </ContextEmptyPanel>
        ) : !hasSupportedProfiles ? (
          <ContextEmptyPanel
            compact
            title={noSupportedContent.title}
            description={noSupportedContent.description}
            primaryAction={{
              label: "Открыть подписки",
              onClick: () => navigateTo("subscriptions"),
            }}
          >
            <p className="text-sm text-on-surface-variant">
              {noSupportedContent.diagnosticsHint}
            </p>
            {(skippedErrors.length > 0 || unsupportedProfileWarnings.length > 0) && (
              <UnsupportedReason
                warnings={unsupportedProfileWarnings}
                skipped_errors={skippedErrors}
                compact
              />
            )}
          </ContextEmptyPanel>
        ) : (
          <NeoPanel
            active={vpnConnected}
            className="flex flex-col gap-4 p-5"
          >
            <div className="absolute bottom-0 left-0 top-0 w-1 bg-primary-fixed/50" />
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0">
                  <h2 className="font-body-md text-body-md font-semibold text-primary">
                    Активный профиль
                  </h2>
                  <p className="mt-1 truncate font-display text-headline-lg-mobile text-on-surface">
                    {profileTitle}
                  </p>
                  {selectedProfile ? (
                    <div className="mt-2 flex flex-wrap gap-1.5">
                      <CapabilityBadge variant="protocol" value="VLESS" />
                      <CapabilityBadge
                        variant="transport"
                        value={transportLabel(selectedProfile.transport)}
                      />
                      <CapabilityBadge
                        variant="security"
                        value={securityLabel(selectedProfile.security)}
                      />
                      {selectedProfile.flow ? (
                        <CapabilityBadge variant="flow" value={selectedProfile.flow} />
                      ) : null}
                    </div>
                  ) : null}
                </div>
              </div>

              {hasMultipleProfiles ? (
                <div className="grid grid-cols-2 gap-2 border-t border-outline-variant/20 pt-4">
                  <div className="flex flex-col">
                    <span className="font-label-caps text-label-caps uppercase text-outline">
                      Можно выбрать
                    </span>
                    <span className="mt-1 font-code-sm text-code-sm text-primary-fixed">
                      {supportedCount}
                    </span>
                  </div>
                  {activePreview ? (
                    <div className="flex flex-col">
                      <span className="font-label-caps text-label-caps uppercase text-outline">
                        В подписке
                      </span>
                      <span className="mt-1 font-code-sm text-code-sm text-primary-fixed">
                        {activePreview.profile_count}
                      </span>
                    </div>
                  ) : null}
                </div>
              ) : (
                <p className="border-t border-outline-variant/20 pt-4 text-sm text-on-surface-variant">
                  В подписке один профиль. Параметры транспорта заданы в нём и на телефоне
                  не переключаются.
                </p>
              )}

              {profileSelectionNotice ? (
                <UnsupportedReason warnings={[profileSelectionNotice]} compact />
              ) : null}

              {canChangeProfile ? (
                <div className="flex flex-col gap-2">
                  <p className="text-sm text-on-surface-variant">
                    Транспорт и безопасность меняются вместе с профилем подписки.
                  </p>
                  <NeoButton
                    type="button"
                    variant="secondary"
                    size="sm"
                    disabled={busy}
                    data-focus-key="change-profile"
                    className="w-full"
                    onClick={() => setProfileSheetOpen(true)}
                  >
                    Выбрать другой профиль
                  </NeoButton>
                </div>
              ) : null}

              {activePreview?.inbound_tag ? (
                <p className="font-code-sm text-[10px] text-on-surface-variant/70">
                  TUN inbound: {activePreview.inbound_tag}
                </p>
              ) : null}
          </NeoPanel>
        )}

        <div className="grid grid-cols-1 gap-3">
          <NeoPanel
            interactive
            clickable
            className="flex items-center justify-start gap-3 p-3"
            onClick={() => navigateTo("subscriptions")}
            role="button"
            tabIndex={0}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                navigateTo("subscriptions");
              }
            }}
          >
            <div className="relative z-10 rounded bg-surface-container p-2 transition-colors group-hover:bg-primary-fixed/20">
              <Link2 className="size-5 text-primary-fixed" />
            </div>
            <div className="relative z-10 flex flex-col">
              <span className={cn("text-sm text-primary", NEO_CARD_HOVER_TITLE_CLASS)}>
                Импорт из URL
              </span>
              <span className="font-label-caps text-label-caps text-on-surface-variant">
                Скопируйте ссылку подписки из кабинета провайдера
              </span>
            </div>
          </NeoPanel>

          {setupIncomplete && (
            <NeoPanel
              interactive
              clickable
              className="flex items-center justify-start gap-3 p-3"
              onClick={() => navigateTo("setup-wizard")}
              role="button"
              tabIndex={0}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  navigateTo("setup-wizard");
                }
              }}
            >
              <div className="relative z-10 rounded bg-surface-container p-2 transition-colors group-hover:bg-primary-fixed/20">
                <Wrench className="size-5 text-primary-fixed" />
              </div>
              <div className="relative z-10 flex flex-col">
                <span className={cn("text-sm text-primary", NEO_CARD_HOVER_TITLE_CLASS)}>
                  Мастер настройки
                </span>
                <span className="font-label-caps text-label-caps text-on-surface-variant">
                  Завершите подготовку Android
                </span>
              </div>
            </NeoPanel>
          )}

          <NeoPanel
            interactive
            clickable
            className="flex items-center justify-start gap-3 p-3"
            onClick={() => {
              requestNavScroll(MOBILE_LOGS_ID);
              navigateTo("advanced");
            }}
            role="button"
            tabIndex={0}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                requestNavScroll(MOBILE_LOGS_ID);
                navigateTo("advanced");
              }
            }}
          >
            <div className="relative z-10 rounded bg-surface-container p-2 transition-colors group-hover:bg-primary-fixed/20">
              <ScrollText className="size-5 text-tertiary-fixed" />
            </div>
            <div className="relative z-10 flex flex-col">
              <span className={cn("text-sm text-primary", NEO_CARD_HOVER_TITLE_CLASS)}>
                Журнал
              </span>
              <span className="font-label-caps text-label-caps text-on-surface-variant">
                Логи Xray на экране настроек
              </span>
            </div>
          </NeoPanel>
        </div>

        <NeoTerminal
          className="hidden h-32 md:flex"
          header="XRAY_LOG"
          events={logStream.events}
          toolbar="compact"
          autoScroll
          autoScrollLocked={logStream.autoScrollLocked}
          onAutoScrollLockedChange={logStream.setAutoScrollLocked}
          onCopySanitized={() => logStream.copySanitizedLines()}
          showCursor
          cursorPulse
          animateLines
          emptyMessage={logEmptyMessage}
        />

        {runtime && (
          <div className="flex items-center gap-2 font-code-sm text-code-sm text-on-surface-variant md:hidden">
            <Signal className="size-4 text-primary-fixed" aria-hidden />
            <span>{runtime.platform}</span>
            <span className="text-outline">·</span>
            <span>{xrayIntegrationLabel(runtime.xray_integration)}</span>
          </div>
        )}
      </section>

      <MobileProfileSheet
        open={profileSheetOpen}
        onOpenChange={setProfileSheetOpen}
        capabilities={capabilities}
        selectedTag={selectedProfileTag}
        notice={profileSelectionNotice}
        busy={busy}
        onSelect={(tag) => {
          void selectProfile(tag).then(() => setProfileSheetOpen(false));
        }}
      />
    </>
  );
}
