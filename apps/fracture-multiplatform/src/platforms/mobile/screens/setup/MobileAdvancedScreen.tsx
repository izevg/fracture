import { useState } from "react";
import { ArrowRight, Download, ScrollText, ShieldCheck, Wrench } from "lucide-react";
import { NeoButton, NeoPanel, SegmentedTabs } from "@/design-system/neo";
import { BypassAdaptersSection } from "@/features/settings";
import { useTransportPaths } from "@/features/telemetry";
import { MobileLogPanel } from "@/platforms/mobile/screens/overlays/MobileLogPanel";
import type { MobileVariant } from "@/platforms/mobile/state/navigation";
import type { UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";
import { cn } from "@/shared/ui/utils";

const tabs = [
  { value: "adapters", label: "Обходы" },
  { value: "system", label: "Система" },
  { value: "logs", label: "Логи" },
] as const;

export function MobileAdvancedScreen({ app, variant = "mobile" }: { app: UseMobileAppReturn; variant?: MobileVariant }) {
  const [tab, setTab] = useState<(typeof tabs)[number]["value"]>("adapters");
  const mobile = variant === "mobile";
  const tv = variant === "tv";
  const paths = useTransportPaths({
    platform: "mobile",
    enabled: app.hasStoredSubscription,
    allowRelayFallback: true,
    refreshKey: app.selectedProfileTag ?? "",
  });
  const webRtcReady = paths.snapshot?.paths.some(({ kind, availability }) =>
    kind === "telemost_sfu" && (availability === "ready" || availability === "consent_required"),
  ) ?? false;

  const system = (
    <section aria-label="Система и обновления" className="grid content-start gap-3">
      <NeoPanel className="grid gap-3 p-4">
        <h2 className="font-display text-lg">Система и обновления</h2>
        <p className="text-sm text-on-surface-variant">
          Android {tv ? "TV · " : "· "}VpnService{app.runtime?.xray_version ? ` · Xray ${app.runtime.xray_version}` : ""}
        </p>
        <NeoButton variant="secondary" className="justify-start" onClick={() => app.openOverlay({ kind: "permissions" })}>
          <ShieldCheck className="size-5 text-tertiary-fixed" aria-hidden /> Разрешения Android
        </NeoButton>
        <NeoButton variant="secondary" className="justify-start" disabled={app.update.status === "checking"} onClick={() => {
          const offer = app.update.offer;
          if (offer) app.openOverlay({ kind: "update", offer });
          else void app.update.check().then((result) => {
            if (result) app.openOverlay({ kind: "update", offer: result });
          });
        }}>
          <Download className="size-5 text-primary-fixed" aria-hidden />
          {app.update.status === "checking" ? "Проверяем…" : app.update.offer ? `Обновление ${app.update.offer.version}` : "Проверить обновления"}
        </NeoButton>
        {app.update.status === "current" && <p role="status" className="text-sm text-primary-fixed">Обновлений нет</p>}
        {app.update.status === "error" && <p role="alert" className="text-sm text-error">Не удалось проверить обновления.</p>}
        <NeoButton variant="ghost" className="justify-between" onClick={() => app.openOverlay({ kind: "whats-new", offer: app.update.offer ?? undefined })}>
          Что нового <ArrowRight className="size-4" aria-hidden />
        </NeoButton>
        <NeoButton variant="ghost" className="justify-start" onClick={() => app.navigateTo("setup-wizard")}>
          <Wrench className="size-4" aria-hidden /> Мастер настройки
        </NeoButton>
      </NeoPanel>
    </section>
  );

  return (
    <div className="grid w-full content-start gap-4">
      <h1 data-screen-heading="" tabIndex={-1} className="neo-focus-ring font-display text-headline-lg-mobile md:text-headline-lg">
        {variant === "tablet" ? "Настройки и диагностика" : "Настройки"}
      </h1>
      {mobile && <SegmentedTabs aria-label="Разделы настроек" options={tabs} value={tab} onValueChange={setTab} />}
      <div className={cn("grid min-w-0 items-start gap-4", !mobile && "grid-cols-[minmax(0,1fr)_minmax(0,1fr)]")}>
        <div className="grid min-w-0 gap-4 empty:hidden">
          {(!mobile || tab === "adapters") && (
            <BypassAdaptersSection variant={variant} webRtcReady={webRtcReady} onStartTvPairing={tv ? app.openTvPairing : undefined} />
          )}
          {!tv && (!mobile || tab === "system") && system}
        </div>
        {tv ? (
          <div className="grid gap-3">
            {system}
            <NeoButton variant="secondary" className="justify-start" onClick={() => app.openOverlay({ kind: "logs" })}>
              <ScrollText className="size-5 text-tertiary-fixed" aria-hidden /> Открыть журнал
            </NeoButton>
          </div>
        ) : (!mobile || tab === "logs") && <MobileLogPanel app={app} />}
      </div>
    </div>
  );
}
