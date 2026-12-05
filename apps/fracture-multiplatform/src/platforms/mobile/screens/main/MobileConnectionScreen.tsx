import { useId } from "react";
import { Route, ShieldAlert } from "lucide-react";

import { HeroConnectionCard, TransportPathSelector } from "@/features/connection";
import { securityLabel, transportLabel } from "@/features/profile";
import { useMetricsStream, useTransportPaths } from "@/features/telemetry";
import { NeoBadge, NeoButton, NeoMetricTile, NeoPanel } from "@/design-system/neo";
import { isTelemetryActive } from "@/shared/connection/phase";
import { formatBitrateParts, formatPingWithUnit, formatTotalTraffic } from "@/shared/format/metric";
import { cn } from "@/shared/ui/utils";
import type { NavMode } from "@/features/navigation";
import type { MobileVariant } from "../../state/navigation";
import type { UseMobileAppReturn } from "../../useMobileApp";

interface MobileConnectionScreenProps {
  app: UseMobileAppReturn;
  variant: MobileVariant;
  navMode?: NavMode;
}

function bitrate(value: number | null | undefined) {
  const { value: rate, unit } = formatBitrateParts(value);
  return unit ? `${rate} ${unit}` : rate;
}

export function MobileConnectionScreen({ app, variant }: MobileConnectionScreenProps) {
  const heading = useId();
  const { connectionPhase, hasStoredSubscription, relayFallback, selectedProfile, vpnStatus } = app;
  const connected = isTelemetryActive(connectionPhase);
  const metrics = useMetricsStream({
    platform: "mobile",
    connected,
    sessionKey: vpnStatus?.session_id ?? selectedProfile?.tag,
  });
  const paths = useTransportPaths({
    platform: "mobile",
    enabled: hasStoredSubscription,
    allowRelayFallback: relayFallback.enabled,
    refreshKey: `${connectionPhase}|${selectedProfile?.tag ?? ""}|${vpnStatus?.session_id ?? ""}`,
  });

  const snapshot = metrics.snapshot;
  const bypassCount = app.routing.draft?.bypass.length ?? 0;
  const routingLabel = app.routing.dirty ? "Маршруты · есть изменения"
    : app.routing.needsReconnect ? "Маршруты · требуется переподключение"
    : bypassCount > 0 ? `Маршруты · исключений: ${bypassCount}`
    : "Маршруты · через VPN";
  const selectedPath = paths.snapshot?.active_path_id ?? null;
  const serverTitle = selectedProfile?.display_name ?? selectedProfile?.tag ?? "Сервер не выбран";
  const metricSize = variant === "mobile" ? "py-1.5" : undefined;
  const protocol = selectedProfile
    ? ["VLESS", transportLabel(selectedProfile.transport), securityLabel(selectedProfile.security), snapshot?.ping_ms != null ? formatPingWithUnit(snapshot.ping_ms) : ""].filter(Boolean).join(" · ")
    : null;

  return (
    <section aria-labelledby={heading} className="grid w-full content-start gap-4">
      <header className={cn("flex flex-wrap items-center justify-between gap-3", variant !== "tablet" && "sr-only")}>
        <h1 id={heading} data-screen-heading="" tabIndex={-1} className="neo-focus-ring font-display text-headline-lg-mobile md:text-headline-lg">Подключение</h1>
        {app.runtime?.vpn_phase === "experimental" && <NeoBadge variant="meta">Android VPN</NeoBadge>}
      </header>
      <div className={cn("grid items-start gap-4", variant === "tablet" && "grid-cols-2", variant === "tv" && "grid-cols-[minmax(0,7fr)_minmax(0,5fr)]")}>
        <div className="grid min-w-0 gap-4">
          <HeroConnectionCard
            variant={variant}
            phase={connectionPhase}
            serverTitle={serverTitle}
            protocolLine={protocol}
            connectedSinceMs={snapshot?.connected_since}
            busy={app.connectionBusy || app.connectionPolicy.disabled}
            xrayVersion={app.runtime?.xray_version}
            onConnect={() => void app.handleConnectionToggle()}
            onDisconnect={() => void app.handleConnectionToggle()}
            onChangeServer={() => app.navigateTo("subscriptions")}
          />
          <div aria-label="Телеметрия подключения" className={cn("grid grid-cols-2 gap-2", variant === "tv" && "grid-cols-4")}>
            <NeoMetricTile className={metricSize} label="RX" value={bitrate(snapshot?.rx_bps)} freshness={metrics.freshness} />
            <NeoMetricTile className={metricSize} label="TX" value={bitrate(snapshot?.tx_bps)} freshness={metrics.freshness} />
            <NeoMetricTile className={metricSize} label="Пинг" value={formatPingWithUnit(snapshot?.ping_ms)} freshness={metrics.freshness} variant="cyan" />
            <NeoMetricTile className={metricSize} label="Трафик" value={formatTotalTraffic(snapshot ? snapshot.rx_bytes_total + snapshot.tx_bytes_total : null)} freshness={metrics.freshness} variant="secondary" />
          </div>
        </div>
        <div className="grid min-w-0 gap-3">
          <TransportPathSelector
            variant={variant}
            paths={paths.snapshot?.paths ?? []}
            selectedPathId={selectedPath}
            comparing={paths.comparing}
            compareDisabled={connected || app.connectionBusy}
            disabled={app.connectionBusy || app.connectionPolicy.disabled || relayFallback.saving}
            onSelect={(id) => void app.selectTransportPath(id)}
            onCompare={() => void paths.compare()}
          />
          {connected && <p className="px-1 text-xs text-on-surface-variant">Для сравнения путей отключите VPN.</p>}
          {!!paths.error && <p role="status" className="text-sm text-error">Не удалось загрузить пути подключения.</p>}
          {relayFallback.showOffer && (
            <NeoPanel className="grid gap-2 p-4">
              <p className="text-sm">Прямой путь недоступен.</p>
              <NeoButton variant="secondary" onClick={() => void relayFallback.retry()}>Повторить через обход</NeoButton>
            </NeoPanel>
          )}
          <NeoButton variant="secondary" className="min-h-11 justify-start" onClick={() => app.navigateTo("routing")}>
            <Route className="size-4 text-tertiary-fixed" aria-hidden />
            {routingLabel}
          </NeoButton>
        </div>
      </div>
      {app.profileGateReason && !connected && (
        <NeoPanel className="flex flex-wrap items-center gap-3 p-4">
          <ShieldAlert className="size-5 text-tertiary-fixed" aria-hidden />
          <p className="flex-1 text-sm">{app.profileGateReason}</p>
          {!hasStoredSubscription && <NeoButton variant="ghost" onClick={() => app.navigateTo("setup-wizard")}>Мастер настройки</NeoButton>}
        </NeoPanel>
      )}
    </section>
  );
}
