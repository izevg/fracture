import {
  CONNECTION_MODE_LABEL,
  CONNECTION_MODE_UNSUPPORTED,
  ConnectionModeSwitch,
  RelayFallbackControls,
} from "@/features/connection";
import { TunnelStatusPanel } from "@/features/connection";
import { ContextEmptyPanel } from "@/features/settings";
import { NeoBadge, NeoButton, NeoConnectionToggle, NeoMetricTile, NeoPanel, NeoScreenFrame } from "@/design-system/neo";
import { NeoTelemetryCharts, NeoTerminal, NeoTopology } from "@/features/telemetry";
import {
  CapabilityBadge,
  ProfileSelector,
  UnsupportedReason,
} from "@/features/profile";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { useLogStream } from "@/features/telemetry";
import { useMetricsStream } from "@/features/telemetry";
import {
  connectionPhaseLabel,
  isConnectingVisual,
  isTelemetryActive,
} from "@/shared/connection/phase";
import {
  noSupportedProfilesContent,
  subscriptionEmptyContent,
} from "@/shared/copy/emptyStates";
import {
  formatBitrateValue,
  formatPingValue,
  formatTotalTraffic,
  logsEmptyHint,
  metricFreshnessTitle,
  metricsEmptyHint,
} from "@/shared/format/metric";
import {
  getValidatedSelectedProfile,
  securityLabel,
  supportedProfiles,
  transportLabel,
  unsupportedProfiles,
} from "@/features/profile";
import { cn } from "@/shared/ui/utils";
import { formatDate } from "@/shared/validation/validation";

type Props = Pick<
  DesktopAppState,
  | "status"
  | "snapshot"
  | "meta"
  | "displayError"
  | "isRecovering"
  | "bootstrapError"
  | "isConnected"
  | "busy"
  | "connectionPhase"
  | "connectionBusy"
  | "connectionPolicy"
  | "handleConnectionToggle"
  | "relayFallback"
  | "navigateToSetupWizard"
  | "capabilities"
  | "selectedProfileTag"
  | "profileSelectionNotice"
  | "selectProfile"
  | "hasInstalledSubscription"
  | "setActiveScreen"
  | "connectionMode"
  | "supportedModes"
  | "modeNotice"
  | "pendingConnectionMode"
  | "modeSwitching"
  | "requestConnectionMode"
  | "confirmConnectionMode"
  | "cancelConnectionMode"
  | "openSubscriptionsWithLocalFile"
>;

export function DesktopConnectionScreen({
  snapshot,
  meta,
  displayError,
  isRecovering,
  bootstrapError,
  isConnected,
  busy,
  connectionPhase,
  connectionPolicy,
  handleConnectionToggle,
  relayFallback,
  navigateToSetupWizard,
  capabilities,
  selectedProfileTag,
  profileSelectionNotice,
  selectProfile,
  hasInstalledSubscription,
  setActiveScreen,
  connectionMode,
  supportedModes,
  modeNotice,
  pendingConnectionMode,
  modeSwitching,
  requestConnectionMode,
  confirmConnectionMode,
  cancelConnectionMode,
  openSubscriptionsWithLocalFile,
}: Props) {
  const toggleLabel = connectionPhaseLabel(connectionPhase);
  const logStream = useLogStream({ platform: "desktop", enabled: true });
  const telemetryActive = isTelemetryActive(connectionPhase);
  const metrics = useMetricsStream({
    platform: "desktop",
    connected: telemetryActive,
  });

  const activeProfile = getValidatedSelectedProfile(capabilities, selectedProfileTag);
  const supportedProfileList = supportedProfiles(capabilities);
  const supportedCount =
    capabilities?.supported_profile_count ?? supportedProfileList.length;
  const hasSupportedProfiles = supportedProfileList.length > 0;
  const showProfileSelector =
    hasInstalledSubscription && capabilities != null && hasSupportedProfiles;
  const noSubscriptionContent = subscriptionEmptyContent("no_subscription", "desktop");
  const noSupportedContent = noSupportedProfilesContent(capabilities);
  const unsupportedProfileWarnings = unsupportedProfiles(capabilities).flatMap(
    (profile) => profile.warnings ?? [],
  );
  const skippedErrors = capabilities?.skipped_errors ?? [];

  const totalTraffic = formatTotalTraffic(
    (metrics.snapshot?.rx_bytes_total ?? 0) + (metrics.snapshot?.tx_bytes_total ?? 0),
  );
  const freshnessTitle = metricFreshnessTitle(metrics.freshness);
  const metricsHint =
    metrics.freshness !== "live"
      ? metricsEmptyHint(metrics.freshness, telemetryActive, metrics.error)
      : null;
  const logEmptyMessage = logsEmptyHint({
    connected: telemetryActive,
    hasLogError: Boolean(logStream.error),
    hasEvents: logStream.events.length > 0,
  });

  return (
    <NeoScreenFrame
      data-screen="desktop-connection"
      title="Подключение"
      actions={
        <NeoBadge
          variant={
            connectionPhase === "connected"
              ? "connected"
              : connectionPhase === "reconnecting"
                ? "reconnecting"
                : "default"
          }
          live={connectionPhase === "connected"}
        >
          {toggleLabel}
        </NeoBadge>
      }
      layout="split"
    >
      <div className="flex w-full flex-col gap-grid-gutter lg:flex-row">
        <section className="flex w-full flex-col items-center justify-center gap-8 py-4 lg:w-1/2 lg:min-h-112">
          <NeoConnectionToggle
            size="lg"
            phase={connectionPhase}
            connected={connectionPhase === "connected"}
            connecting={isConnectingVisual(connectionPhase)}
            onToggle={handleConnectionToggle}
            label={toggleLabel}
            disabled={
              connectionPolicy.disabled ||
              (Boolean(bootstrapError) && connectionPolicy.intent === "start")
            }
          />

          {connectionMode === "proxy" ? <RelayFallbackControls {...relayFallback} /> : null}

          <ConnectionModeSwitch
            mode={connectionMode}
            activeMode={isConnected ? snapshot?.mode : null}
            disabled={modeSwitching || connectionPhase === "disconnecting"}
            supportedModes={supportedModes}
            pendingMode={pendingConnectionMode}
            onSelect={(mode) => void requestConnectionMode(mode)}
            onConfirm={() => void confirmConnectionMode()}
            onCancel={cancelConnectionMode}
          />

          {modeNotice ? (
            <NeoPanel className="w-full max-w-xl border-error/40 bg-error-container/10 p-4" role="alert">
              <p className="font-body-md text-body-md text-on-surface">
                {CONNECTION_MODE_UNSUPPORTED[modeNotice.mode]}
              </p>
              <NeoButton
                variant="ghost"
                size="sm"
                className="mt-3 min-h-11"
                disabled={modeSwitching}
                onClick={() => void requestConnectionMode(modeNotice.fallback)}
              >
                Переключить на «{CONNECTION_MODE_LABEL[modeNotice.fallback]}»
              </NeoButton>
            </NeoPanel>
          ) : null}

          {!hasInstalledSubscription ? (
            <ContextEmptyPanel
              className="max-w-xl"
              compact
              title={noSubscriptionContent.title}
              description={noSubscriptionContent.description}
              primaryAction={{
                label: noSubscriptionContent.primaryCta.label,
                onClick: () => setActiveScreen("subscriptions"),
              }}
              secondaryAction={
                noSubscriptionContent.secondaryCta
                  ? {
                      label: noSubscriptionContent.secondaryCta.label,
                      onClick: openSubscriptionsWithLocalFile,
                    }
                  : undefined
              }
            />
          ) : !hasSupportedProfiles ? (
            <ContextEmptyPanel
              className="max-w-xl"
              compact
              title={noSupportedContent.title}
              description={noSupportedContent.description}
              primaryAction={{
                label: "Обновить подписку",
                onClick: () => setActiveScreen("subscriptions"),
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
              active={isConnected}
              className={cn(
                "w-full max-w-xl overflow-hidden p-5",
                !activeProfile && "border-outline-variant/20",
              )}
            >
              <div className="absolute bottom-0 left-0 top-0 w-1 bg-primary-fixed/50" />
              <div className="mb-4 flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <p className="font-label-caps text-label-caps text-on-surface-variant">
                    Активный узел
                  </p>
                  <h3 className="mt-1 truncate font-display text-headline-lg-mobile text-on-surface">
                    {activeProfile
                      ? activeProfile.display_name || activeProfile.tag
                      : "—"}
                  </h3>
                  {activeProfile ? (
                    <div className="mt-2 flex flex-wrap gap-1.5">
                      <CapabilityBadge variant="protocol" value="VLESS" />
                      <CapabilityBadge
                        variant="transport"
                        value={transportLabel(activeProfile.transport)}
                      />
                      <CapabilityBadge
                        variant="security"
                        value={securityLabel(activeProfile.security)}
                      />
                      {activeProfile.flow ? (
                        <CapabilityBadge variant="flow" value={activeProfile.flow} />
                      ) : null}
                    </div>
                  ) : null}
                </div>
                <NeoBadge variant="protocol">
                  {formatPingValue(metrics.snapshot?.ping_ms)} мс
                </NeoBadge>
              </div>

              <div className="grid grid-cols-2 gap-4 border-t border-outline-variant/20 pt-4">
                <div>
                  <p className="font-label-caps text-[10px] text-on-surface-variant">
                    Поддерживается
                  </p>
                  <p className="mt-1 font-code-sm text-sm text-on-background">
                    {supportedCount}
                  </p>
                </div>
                <div>
                  <p className="font-label-caps text-[10px] text-on-surface-variant">
                    Профили
                  </p>
                  <p className="mt-1 font-code-sm text-sm text-on-background">
                    {meta?.profile_count ?? "—"}
                  </p>
                </div>
                <div className="col-span-2">
                  <p className="font-label-caps text-[10px] text-on-surface-variant">
                    Обновлено
                  </p>
                  <p className="mt-1 font-code-sm text-sm text-on-background">
                    {formatDate(meta?.last_update)}
                  </p>
                </div>
              </div>

              {profileSelectionNotice ? (
                <div className="mt-4">
                  <UnsupportedReason warnings={[profileSelectionNotice]} compact />
                </div>
              ) : null}

              {showProfileSelector ? (
                <div className="mt-4 border-t border-outline-variant/20 pt-4">
                  <p className="mb-2 font-label-caps text-label-caps text-on-surface-variant">
                    Профиль
                  </p>
                  <ProfileSelector
                    capabilities={capabilities}
                    selectedTag={selectedProfileTag}
                    busy={busy}
                    onSelect={(tag) => void selectProfile(tag)}
                    compact
                  />
                </div>
              ) : null}
            </NeoPanel>
          )}
        </section>

        <aside className="flex w-full flex-col gap-4 lg:w-1/2">
          {isRecovering && (
            <NeoPanel className="border-tertiary-fixed/30 bg-tertiary-container/10 p-4">
              <p className="font-body-md text-body-md text-on-surface">
                {displayError ?? "Восстанавливаем подключение…"}
              </p>
            </NeoPanel>
          )}

          {displayError && !isRecovering && (
            <NeoPanel
              className="border-error/40 bg-error-container/10 p-4"
              role="alert"
            >
              <p className="font-body-md text-body-md text-error">{displayError}</p>
              {bootstrapError && (
                <NeoButton
                  variant="ghost"
                  size="sm"
                  className="mt-3"
                  onClick={() => navigateToSetupWizard()}
                >
                  Мастер настройки
                </NeoButton>
              )}
            </NeoPanel>
          )}

          {snapshot?.mode === "tunnel" ? (
            <TunnelStatusPanel tunnel={snapshot.tunnel} />
          ) : null}

          <NeoTopology
            mode={snapshot?.mode ?? connectionMode}
            flowActive={isConnected}
            orientation="horizontal"
            className="py-2 md:py-2"
          />

          <NeoPanel className="p-4 md:p-6">
            <div className="mb-4 flex items-center justify-between gap-3">
              <div className="min-w-0">
                <h2 className="font-display text-lg text-on-surface">Телеметрия</h2>
                {metricsHint ? (
                  <p className="mt-1 text-sm text-on-surface-variant">{metricsHint}</p>
                ) : null}
              </div>
              <NeoBadge variant={metrics.freshness === "live" ? "connected" : "default"}>
                {freshnessTitle}
              </NeoBadge>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <NeoMetricTile
                label="RX SPEED"
                variant="cyan"
                value={formatBitrateValue(metrics.snapshot?.rx_bps)}
                unit="Mbps"
                freshness={metrics.freshness}
              />
              <NeoMetricTile
                label="TX SPEED"
                variant="secondary"
                value={formatBitrateValue(metrics.snapshot?.tx_bps)}
                unit="Mbps"
                freshness={metrics.freshness}
              />
            </div>

            <NeoTelemetryCharts
              className="mt-4"
              history={metrics.history}
              freshness={metrics.freshness}
            />
          </NeoPanel>

          <div className="grid grid-cols-2 gap-3">
            <NeoPanel className="flex flex-col items-center justify-center p-4 text-center">
              <span className="font-label-caps text-[10px] text-on-surface-variant">
                AVERAGE PING
              </span>
              <p className="mt-2 font-code-sm text-3xl text-on-surface">
                {formatPingValue(metrics.snapshot?.ping_ms)}
                <span className="ml-1 text-sm text-on-surface-variant">мс</span>
              </p>
            </NeoPanel>
            <NeoPanel className="flex flex-col items-center justify-center p-4 text-center">
              <span className="font-label-caps text-[10px] text-on-surface-variant">
                TOTAL TRAFFIC
              </span>
              <p className="mt-2 font-code-sm text-3xl text-on-surface">
                {totalTraffic}
              </p>
            </NeoPanel>
          </div>

          <NeoTerminal
            header="XRAY_LOG_STREAM"
            events={logStream.events}
            toolbar="compact"
            autoScroll
            autoScrollLocked={logStream.autoScrollLocked}
            onAutoScrollLockedChange={logStream.setAutoScrollLocked}
            onCopySanitized={() => logStream.copySanitizedLines()}
            showCursor
            cursorPulse
            animateLines
            className="h-40 md:h-48"
            emptyMessage={logEmptyMessage}
          />
        </aside>
      </div>
    </NeoScreenFrame>
  );
}
